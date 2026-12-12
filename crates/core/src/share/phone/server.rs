//! The listener that hands the files of one share to one phone.
//!
//! What is exposed, and for how long:
//!
//! - **Where**: plain HTTP on one address of the PC, the one given to
//!   [`Server::start`] (the home-network address), on a port the system
//!   picks. Nothing listens on the PC's other addresses. A device whose
//!   own address is not a private, link-local or loopback one is
//!   answered 404.
//! - **What**: the page at `/<code>`, and each listed file at
//!   `/<code>/<number>` (to play or show) and `/<code>/<number>/save`
//!   (to save). Files are reached by their number in the list only: no
//!   name or path in a request is ever looked at. Everything else is
//!   answered 404, as is every method but GET and HEAD.
//! - **To whom**: the first device that asks with the right code. Any
//!   other device is answered 404 from then on, code or no code.
//! - **How long**: until [`Options::lives`] has passed (ten minutes),
//!   until every file was saved whole once, or until [`Server::stop`] or
//!   the drop of the [`Server`], whichever is first. The listener is
//!   closed then. A save running when the time runs out or the last file
//!   is saved is finished; `stop` cuts everything off.
//! - **Limits**: [`MOST_CONNECTIONS`] connections at once, each closed
//!   after one answer; a connection that has not said what it wants
//!   within [`Options::header_wait`] is closed.
//! - Every answer says `no-store`, `no-referrer` and `nosniff`.
//!
//! No admin rights are needed: it is an ordinary listening socket. The
//! address, the code and the files' names are never logged.

use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::{Code, HEADER_WAIT, Kind, LIVES, MOST_CONNECTIONS, State, content_type, kind, page};

/// How often the listener looks for a connection and at the clock.
const TICK: Duration = Duration::from_millis(20);
/// The longest a request's first lines may be.
const MOST_HEADER: usize = 8 * 1024;
/// How long a phone may take to accept the next piece of a file.
const WRITE_WAIT: Duration = Duration::from_secs(30);
/// How much of a file is read and sent at a time.
const PIECE: usize = 64 * 1024;

/// The times a share keeps. [`Options::default`] is the app's.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// How long the code is good for.
    pub lives: Duration,
    /// How long a connection may take to say what it wants.
    pub header_wait: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            lives: LIVES,
            header_wait: HEADER_WAIT,
        }
    }
}

/// Names the device at the other end of a connection.
type Who = Box<dyn Fn(SocketAddr) -> IpAddr + Send>;

struct Sent {
    path: PathBuf,
    name: String,
    kind: Kind,
    /// Its length when the share began, for the share saved so far.
    length: u64,
}

struct Shared {
    code: Code,
    files: Vec<Sent>,
    options: Options,
    started: Instant,
    /// The card closed: nothing more is sent, not even of a running save.
    stop: AtomicBool,
    /// The listener is closed.
    closed: AtomicBool,
    connections: AtomicUsize,
    told: Mutex<Told>,
}

/// What the phone has done so far.
#[derive(Default)]
struct Told {
    /// The one device admitted.
    device: Option<IpAddr>,
    opened: bool,
    saved: Vec<Saved>,
    /// Saves being sent right now.
    saving: usize,
}

/// How much of one file the phone has saved.
#[derive(Default, Clone)]
struct Saved {
    /// The parts sent for saving, apart and in order.
    parts: Vec<(u64, u64)>,
    whole: bool,
}

impl Saved {
    fn bytes(&self) -> u64 {
        self.parts.iter().map(|(from, to)| to - from).sum()
    }

    /// Notes that `from..to` of a file `length` long was sent.
    fn add(&mut self, from: u64, to: u64, length: u64) {
        self.parts.push((from, to));
        self.parts.sort_unstable();
        let mut joined: Vec<(u64, u64)> = Vec::with_capacity(self.parts.len());
        for &(from, to) in &self.parts {
            match joined.last_mut() {
                Some(last) if from <= last.1 => last.1 = last.1.max(to),
                _ => joined.push((from, to)),
            }
        }
        self.parts = joined;
        if self.bytes() >= length {
            self.whole = true;
        }
    }
}

/// The files of one share, served to one phone until the share ends.
pub struct Server {
    shared: Arc<Shared>,
    address: String,
    listener: Option<JoinHandle<()>>,
}

impl Server {
    /// Starts serving `files` on a random port of `at`, with a new code.
    pub fn start(files: Vec<PathBuf>, at: IpAddr) -> io::Result<Self> {
        Self::start_with(files, at, Options::default())
    }

    pub fn start_with(files: Vec<PathBuf>, at: IpAddr, options: Options) -> io::Result<Self> {
        Self::begin(files, at, options, Box::new(|peer| peer.ip()))
    }

    fn begin(files: Vec<PathBuf>, at: IpAddr, options: Options, who: Who) -> io::Result<Self> {
        if files.is_empty() {
            return Err(io::Error::other("there is nothing to send"));
        }
        let files = files
            .into_iter()
            .map(|path| {
                let length = fs::metadata(&path)?.len();
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                Ok(Sent {
                    kind: kind(&path),
                    path,
                    name,
                    length,
                })
            })
            .collect::<io::Result<Vec<Sent>>>()?;
        let code = Code::new()?;
        let listener = TcpListener::bind(SocketAddr::new(at, 0))?;
        listener.set_nonblocking(true)?;
        let address = format!("http://{}/{}", listener.local_addr()?, code.as_str());
        let shared = Arc::new(Shared {
            code,
            told: Mutex::new(Told {
                saved: vec![Saved::default(); files.len()],
                ..Told::default()
            }),
            files,
            options,
            started: Instant::now(),
            stop: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            connections: AtomicUsize::new(0),
        });
        let listening = shared.clone();
        let listener = thread::Builder::new()
            .name("phone-listener".into())
            .spawn(move || listen(&listening, listener, &who))?;
        log::info!("sending {} files to a phone", shared.files.len());
        Ok(Self {
            shared,
            address,
            listener: Some(listener),
        })
    }

    /// The address the phone opens: `http://<ip>:<port>/<code>`. It is
    /// shown as a QR code and never logged.
    pub fn address(&self) -> &str {
        &self.address
    }

    /// What the card says now.
    pub fn state(&self) -> State {
        self.shared.state()
    }

    /// Ends the share: the listener closes and nothing more is sent.
    /// When this returns, the port is closed.
    pub fn stop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        if let Some(listener) = self.listener.take() {
            let _ = listener.join();
            log::info!("sending to a phone ended");
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Takes connections until the share ends, then closes the port.
fn listen(shared: &Arc<Shared>, listener: TcpListener, who: &Who) {
    while shared.serving() {
        let (stream, peer) = match listener.accept() {
            Ok(accepted) => accepted,
            Err(_) => {
                thread::sleep(TICK);
                continue;
            }
        };
        if shared.connections.load(Ordering::SeqCst) >= MOST_CONNECTIONS {
            continue;
        }
        let device = who(peer);
        shared.connections.fetch_add(1, Ordering::SeqCst);
        let serving = Connection(shared.clone());
        let spawned = thread::Builder::new()
            .name("phone-connection".into())
            .spawn(move || {
                // An accepted socket may take after the listener.
                if stream.set_nonblocking(false).is_ok() {
                    serving.0.answer(stream, device);
                }
            });
        if let Err(e) = spawned {
            log::warn!("a connection from a phone could not be served: {e}");
        }
    }
    drop(listener);
    shared.closed.store(true, Ordering::SeqCst);
}

/// One connection being served. Its drop gives the place back.
struct Connection(Arc<Shared>);

impl Drop for Connection {
    fn drop(&mut self) {
        self.0.connections.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Method {
    Get,
    Head,
    Other,
}

struct Request {
    method: Method,
    /// The path and the query, as sent.
    target: String,
    range: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
enum Route {
    NotFound,
    Page,
    File { place: usize, save: bool },
}

impl Shared {
    fn told(&self) -> MutexGuard<'_, Told> {
        self.told.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn all_saved(&self) -> bool {
        self.told().saved.iter().all(|saved| saved.whole)
    }

    /// Whether a new request is still answered.
    fn serving(&self) -> bool {
        !self.stop.load(Ordering::SeqCst)
            && self.started.elapsed() < self.options.lives
            && !self.all_saved()
    }

    fn state(&self) -> State {
        let told = self.told();
        let of = self.files.len();
        let saved = told.saved.iter().filter(|saved| saved.whole).count();
        let closed = self.closed.load(Ordering::SeqCst);
        if saved == of && closed {
            return State::Saved;
        }
        if self.stop.load(Ordering::SeqCst) || (closed && told.saving == 0) {
            return State::Expired;
        }
        let bytes: u64 = told.saved.iter().map(Saved::bytes).sum();
        if told.saving > 0 || bytes > 0 || saved > 0 {
            let all: u64 = self.files.iter().map(|file| file.length).sum();
            let percent = if saved == of {
                100
            } else {
                (u128::from(bytes) * 100 / u128::from(all.max(1))).min(100) as u8
            };
            return State::Saving { percent, saved, of };
        }
        if told.opened {
            State::Opened
        } else {
            State::Code
        }
    }

    /// What `request` from `device` is answered with. This is where a
    /// device is admitted: the first to ask with the right code.
    fn route(&self, request: &Request, device: IpAddr) -> Route {
        if request.method == Method::Other || !is_local(device) || !self.serving() {
            return Route::NotFound;
        }
        let path = request.target.split('?').next().unwrap_or_default();
        let Some(path) = path.strip_prefix('/') else {
            return Route::NotFound;
        };
        let mut parts = path.split('/');
        let code = parts.next().unwrap_or_default();
        if !same(code.as_bytes(), self.code.as_str().as_bytes()) {
            return Route::NotFound;
        }
        let rest: Vec<&str> = parts.collect();
        let route = match rest.as_slice() {
            [] | [""] => Route::Page,
            [number] => self.file(number, false),
            [number, "save"] => self.file(number, true),
            _ => Route::NotFound,
        };
        if route == Route::NotFound {
            return route;
        }
        let mut told = self.told();
        match told.device {
            Some(admitted) if admitted != device => return Route::NotFound,
            Some(_) => {}
            None => told.device = Some(device),
        }
        if route == Route::Page {
            told.opened = true;
        }
        route
    }

    /// The listed file with this number, counted from 1.
    fn file(&self, number: &str, save: bool) -> Route {
        let plain = !number.is_empty()
            && number.len() <= 4
            && number.bytes().all(|digit| digit.is_ascii_digit())
            && !number.starts_with('0');
        match number.parse::<usize>() {
            Ok(number) if plain && number <= self.files.len() => Route::File {
                place: number - 1,
                save,
            },
            _ => Route::NotFound,
        }
    }

    fn answer(&self, mut stream: TcpStream, device: IpAddr) {
        let _ = stream.set_write_timeout(Some(WRITE_WAIT));
        let Some(request) = read_request(&mut stream, self.options.header_wait) else {
            return;
        };
        let head = request.method == Method::Head;
        // An error is the phone going away: there is nobody to tell.
        let _ = match self.route(&request, device) {
            Route::NotFound => not_found(&mut stream, head),
            Route::Page => {
                let names: Vec<(String, Kind)> = self
                    .files
                    .iter()
                    .map(|file| (file.name.clone(), file.kind))
                    .collect();
                let page = page(self.code.as_str(), &names);
                send(
                    &mut stream,
                    "200 OK",
                    "text/html; charset=utf-8",
                    PAGE_POLICY,
                    page.as_bytes(),
                    head,
                )
            }
            Route::File { place, save } => self.send_file(&mut stream, place, save, &request),
        };
        let _ = stream.flush();
    }

    fn send_file(
        &self,
        stream: &mut TcpStream,
        place: usize,
        save: bool,
        request: &Request,
    ) -> io::Result<()> {
        let head = request.method == Method::Head;
        let file = &self.files[place];
        let opened = fs::File::open(&file.path).and_then(|open| {
            let length = open.metadata()?.len();
            Ok((open, length))
        });
        let Ok((mut open, length)) = opened else {
            return not_found(stream, head);
        };
        let (from, to, part) = match &request.range {
            None => (0, length, false),
            Some(asked) => match range(asked, length) {
                Some((from, to)) => (from, to, true),
                None => {
                    let more = format!("Content-Range: bytes */{length}\r\n");
                    let top = top("416 Range Not Satisfiable", "text/plain", 0, &more);
                    return stream.write_all(top.as_bytes());
                }
            },
        };
        let mut more = String::from("Accept-Ranges: bytes\r\n");
        if part {
            more += &format!("Content-Range: bytes {from}-{}/{length}\r\n", to - 1);
        }
        if save {
            more += &format!(
                "Content-Disposition: attachment; filename=\"{}\"; filename*=UTF-8''{}\r\n",
                plain_name(&file.name),
                percent_encoded(&file.name)
            );
        }
        let status = if part {
            "206 Partial Content"
        } else {
            "200 OK"
        };
        let top = top(status, content_type(&file.path), to - from, &more);
        stream.write_all(top.as_bytes())?;
        if head {
            return Ok(());
        }
        let _saving = save.then(|| Saving::begin(self));
        if save && length == 0 {
            self.told().saved[place].add(0, 0, 0);
        }
        open.seek(SeekFrom::Start(from))?;
        let mut piece = vec![0u8; PIECE];
        let mut at = from;
        while at < to {
            if self.stop.load(Ordering::SeqCst) {
                return Ok(());
            }
            let want = usize::try_from(to - at).map_or(PIECE, |left| left.min(PIECE));
            let got = open.read(&mut piece[..want])?;
            if got == 0 {
                // The file got shorter under the share.
                break;
            }
            stream.write_all(&piece[..got])?;
            let next = at + got as u64;
            if save {
                self.told().saved[place].add(at, next, length);
            }
            at = next;
        }
        Ok(())
    }
}

/// A save being sent. The card says Saving while one is.
struct Saving<'a>(&'a Shared);

impl<'a> Saving<'a> {
    fn begin(shared: &'a Shared) -> Self {
        shared.told().saving += 1;
        Self(shared)
    }
}

impl Drop for Saving<'_> {
    fn drop(&mut self) {
        self.0.told().saving -= 1;
    }
}

/// Whether `device` is on this PC or on a network of its own, not out on
/// the internet.
fn is_local(device: IpAddr) -> bool {
    match device {
        IpAddr::V4(address) => {
            address.is_private() || address.is_loopback() || address.is_link_local()
        }
        IpAddr::V6(address) => address.is_loopback(),
    }
}

/// Whether two texts are the same, taking as long for a near miss as for
/// a far one.
fn same(one: &[u8], other: &[u8]) -> bool {
    one.len() == other.len()
        && one
            .iter()
            .zip(other)
            .fold(0u8, |differ, (a, b)| differ | (a ^ b))
            == 0
}

/// Reads a request's first lines. `None` when they do not come whole
/// within `wait`, are too long or are not HTTP.
fn read_request(stream: &mut TcpStream, wait: Duration) -> Option<Request> {
    let until = Instant::now() + wait;
    let mut bytes = Vec::new();
    let mut piece = [0u8; 1024];
    let end = loop {
        let left = until
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())?;
        stream.set_read_timeout(Some(left)).ok()?;
        let got = stream.read(&mut piece).ok()?;
        if got == 0 {
            return None;
        }
        bytes.extend_from_slice(&piece[..got]);
        if let Some(end) = bytes.windows(4).position(|four| four == b"\r\n\r\n") {
            break end;
        }
        if bytes.len() > MOST_HEADER {
            return None;
        }
    };
    let text = std::str::from_utf8(&bytes[..end]).ok()?;
    let mut lines = text.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, target, version) = (first.next()?, first.next()?, first.next()?);
    if first.next().is_some() || !version.starts_with("HTTP/1.") {
        return None;
    }
    let range = lines.find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("range")
            .then(|| value.trim().to_string())
    });
    Some(Request {
        method: match method {
            "GET" => Method::Get,
            "HEAD" => Method::Head,
            _ => Method::Other,
        },
        target: target.to_string(),
        range,
    })
}

/// The bytes a `Range` header asks for of a file `length` long, as
/// `from..to`. `None` when it asks for none of the file, or for several
/// parts.
fn range(asked: &str, length: u64) -> Option<(u64, u64)> {
    let (from, to) = asked.strip_prefix("bytes=")?.trim().split_once('-')?;
    let number = |text: &str| {
        (!text.is_empty() && text.bytes().all(|digit| digit.is_ascii_digit()))
            .then(|| text.parse::<u64>().ok())
            .flatten()
    };
    let (from, to) = match (from, to) {
        // The last so many bytes.
        ("", last) => {
            let last = number(last)?;
            (length.saturating_sub(last), length)
        }
        (from, "") => (number(from)?, length),
        (from, to) => (number(from)?, number(to)?.checked_add(1)?.min(length)),
    };
    (from < to).then_some((from, to))
}

/// What only the page is allowed to load: itself and the share's files.
const PAGE_POLICY: &str = "Content-Security-Policy: default-src 'none'; img-src 'self'; \
     media-src 'self'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; \
     base-uri 'none'; form-action 'none'; frame-ancestors 'none'\r\n";

/// The lines every answer starts with. `more` is whole header lines.
fn top(status: &str, content: &str, length: u64, more: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content}\r\n\
         Content-Length: {length}\r\n\
         Cache-Control: no-store\r\n\
         Referrer-Policy: no-referrer\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Connection: close\r\n\
         {more}\r\n"
    )
}

fn send(
    stream: &mut TcpStream,
    status: &str,
    content: &str,
    more: &str,
    body: &[u8],
    head: bool,
) -> io::Result<()> {
    stream.write_all(top(status, content, body.len() as u64, more).as_bytes())?;
    if !head {
        stream.write_all(body)?;
    }
    Ok(())
}

fn not_found(stream: &mut TcpStream, head: bool) -> io::Result<()> {
    send(
        stream,
        "404 Not Found",
        "text/plain",
        "",
        b"Not found",
        head,
    )
}

/// `name` for a header's quoted text: plain letters only.
fn plain_name(name: &str) -> String {
    name.chars()
        .map(|letter| match letter {
            '"' | '\\' => '_',
            letter if letter.is_ascii() && !letter.is_ascii_control() => letter,
            _ => '_',
        })
        .collect()
}

/// `name` for a header's `filename*`: every byte but plain letters and
/// digits spelled out.
fn percent_encoded(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_') {
            out.push(char::from(byte));
        } else {
            out += &format!("%{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, Shutdown};
    use std::sync::atomic::AtomicU8;

    use tempfile::TempDir;

    use super::*;

    const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

    /// A share on the loopback address, and the test's HTTP client.
    struct Share {
        _dir: TempDir,
        server: Server,
        at: SocketAddr,
        code: String,
        /// The last number of the address the next request seems to come
        /// from: `192.168.1.<device>`. Two addresses of the PC itself
        /// cannot be had on every system, so the device is named here.
        device: Arc<AtomicU8>,
    }

    struct Reply {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    }

    impl Reply {
        fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(header, _)| header == name)
                .map(|(_, value)| value.as_str())
        }

        fn text(&self) -> String {
            String::from_utf8_lossy(&self.body).into_owned()
        }
    }

    /// The bytes of a test file: every byte tells where in the file it is.
    fn bytes(length: usize) -> Vec<u8> {
        (0..length).map(|place| (place % 251) as u8).collect()
    }

    const VIDEO: usize = 100_000;
    const PICTURE: usize = 5_000;

    impl Share {
        /// `a.mp4` and `b.png`, shared with the app's own times.
        fn new() -> Self {
            Self::with(&[("a.mp4", VIDEO), ("b.png", PICTURE)], Options::default())
        }

        fn with(files: &[(&str, usize)], options: Options) -> Self {
            let dir = TempDir::new().unwrap();
            let files = files
                .iter()
                .map(|(name, length)| {
                    let path = dir.path().join(name);
                    fs::write(&path, bytes(*length)).unwrap();
                    path
                })
                .collect();
            Self::of(dir, files, options)
        }

        fn of(dir: TempDir, files: Vec<PathBuf>, options: Options) -> Self {
            let device = Arc::new(AtomicU8::new(2));
            let who = {
                let device = device.clone();
                Box::new(move |_| {
                    IpAddr::V4(Ipv4Addr::new(192, 168, 1, device.load(Ordering::SeqCst)))
                })
            };
            let server = Server::begin(files, LOOPBACK, options, who).unwrap();
            let (at, code) = server
                .address()
                .strip_prefix("http://")
                .unwrap()
                .split_once('/')
                .unwrap();
            Self {
                at: at.parse().unwrap(),
                code: code.to_string(),
                _dir: dir,
                server,
                device,
            }
        }

        fn connect(&self) -> io::Result<TcpStream> {
            let stream = TcpStream::connect_timeout(&self.at, Duration::from_secs(2))?;
            stream.set_read_timeout(Some(Duration::from_secs(10)))?;
            Ok(stream)
        }

        /// Sends `request` and reads the answer to its end.
        fn ask(&self, request: &str) -> Option<Reply> {
            let mut stream = self.connect().ok()?;
            stream.write_all(request.as_bytes()).ok()?;
            let mut answer = Vec::new();
            stream.read_to_end(&mut answer).ok()?;
            parse(&answer)
        }

        fn get(&self, path: &str) -> Reply {
            self.ask(&format!("GET {path} HTTP/1.1\r\nHost: pc\r\n\r\n"))
                .expect("an answer")
        }

        fn get_range(&self, path: &str, range: &str) -> Reply {
            self.ask(&format!(
                "GET {path} HTTP/1.1\r\nHost: pc\r\nRange: {range}\r\n\r\n"
            ))
            .expect("an answer")
        }

        /// `/code` followed by `rest`.
        fn path(&self, rest: &str) -> String {
            format!("/{}{rest}", self.code)
        }

        /// Makes the next requests come from another device.
        fn as_device(&self, device: u8) {
            self.device.store(device, Ordering::SeqCst);
        }

        /// Whether this share no longer answers: its port refuses, or
        /// the port has gone to another test's listener, which does not
        /// serve this share's code. Tests run side by side, and the
        /// system hands a freed port out again.
        fn refuses_connections(&self) -> bool {
            self.ask(&format!(
                "GET {} HTTP/1.1\r\nHost: pc\r\n\r\n",
                self.path("")
            ))
            .is_none_or(|reply| reply.status != 200)
        }

        fn wait_for(&self, state: State) {
            let started = Instant::now();
            while self.server.state() != state {
                assert!(
                    started.elapsed() < Duration::from_secs(10),
                    "never {state:?}, still {:?}",
                    self.server.state()
                );
                thread::sleep(Duration::from_millis(5));
            }
        }
    }

    fn parse(answer: &[u8]) -> Option<Reply> {
        let end = answer.windows(4).position(|four| four == b"\r\n\r\n")?;
        let top = std::str::from_utf8(&answer[..end]).ok()?;
        let mut lines = top.split("\r\n");
        let status = lines.next()?.split(' ').nth(1)?.parse().ok()?;
        let headers = lines
            .filter_map(|line| line.split_once(": "))
            .map(|(name, value)| (name.to_lowercase(), value.to_string()))
            .collect();
        Some(Reply {
            status,
            headers,
            body: answer[end + 4..].to_vec(),
        })
    }

    #[test]
    fn the_address_is_the_given_address_a_random_port_and_a_32_character_path() {
        let share = Share::new();

        assert_eq!(share.at.ip(), LOOPBACK);
        assert_ne!(share.at.port(), 0);
        assert_eq!(share.code.len(), 32);
        assert!(share.code.chars().all(|c| c.is_ascii_hexdigit()));
        // The next share has another path.
        assert_ne!(Share::new().code, share.code);
    }

    #[test]
    fn nothing_is_served_without_files() {
        assert!(Server::start(Vec::new(), LOOPBACK).is_err());
        let missing = vec![PathBuf::from("/nowhere/a.mp4")];
        assert!(Server::start(missing, LOOPBACK).is_err());
    }

    #[test]
    fn the_page_and_the_files_by_number_are_served_to_who_has_the_code() {
        let share = Share::new();

        let page = share.get(&share.path(""));
        assert_eq!(page.status, 200);
        assert_eq!(
            page.header("content-type"),
            Some("text/html; charset=utf-8")
        );
        assert!(page.text().contains("Save all (2)"));
        assert!(page.text().contains("a.mp4"));

        let video = share.get(&share.path("/1"));
        assert_eq!(video.status, 200);
        assert_eq!(video.header("content-type"), Some("video/mp4"));
        assert_eq!(video.body, bytes(VIDEO));
        assert_eq!(video.header("content-disposition"), None);

        let picture = share.get(&share.path("/2/save"));
        assert_eq!(picture.status, 200);
        assert_eq!(picture.header("content-type"), Some("image/png"));
        assert_eq!(picture.body, bytes(PICTURE));
        assert_eq!(
            picture.header("content-disposition"),
            Some("attachment; filename=\"b.png\"; filename*=UTF-8''b.png")
        );
    }

    #[test]
    fn no_answer_is_cached_or_guessed_at() {
        let share = Share::new();
        let paths = [share.path(""), share.path("/1"), "/wrong".to_string()];

        for path in paths {
            let reply = share.get(&path);

            assert_eq!(reply.header("cache-control"), Some("no-store"), "{path}");
            assert_eq!(reply.header("referrer-policy"), Some("no-referrer"));
            assert_eq!(reply.header("x-content-type-options"), Some("nosniff"));
            assert_eq!(reply.header("connection"), Some("close"));
        }
    }

    #[test]
    fn only_the_listed_files_are_served_and_only_by_number() {
        let share = Share::new();
        // The device is admitted, so that only the path is refused.
        assert_eq!(share.get(&share.path("")).status, 200);
        let folder = share._dir.path().display().to_string();
        let refused = [
            "/".to_string(),
            "/1".to_string(),
            "/00000000000000000000000000000000".to_string(),
            "/00000000000000000000000000000000/1".to_string(),
            share.path("/0"),
            share.path("/3"),
            share.path("/01"),
            share.path("/+1"),
            share.path("/-1"),
            share.path("/1.0"),
            share.path("/a.mp4"),
            share.path("/1/a.mp4"),
            share.path("/1/save/again"),
            share.path("/1/../2"),
            share.path("/../a.mp4"),
            share.path(&format!("/{folder}/a.mp4")),
            share.path("/%31"),
            share.path("/18446744073709551617"),
            format!("/{}", share.code.to_uppercase().replace('0', "O")),
            format!("{}/1", &share.path("")[..32]),
        ];

        for path in refused {
            let reply = share.get(&path);

            assert_eq!(reply.status, 404, "{path}");
            assert_eq!(reply.text(), "Not found");
        }
    }

    #[test]
    fn only_get_and_head_are_answered() {
        let share = Share::new();
        let path = share.path("/2");

        for method in ["POST", "PUT", "DELETE", "OPTIONS", "PATCH", "get"] {
            let reply = share
                .ask(&format!("{method} {path} HTTP/1.1\r\nHost: pc\r\n\r\n"))
                .unwrap();
            assert_eq!(reply.status, 404, "{method}");
        }

        let head = share
            .ask(&format!("HEAD {path} HTTP/1.1\r\nHost: pc\r\n\r\n"))
            .unwrap();
        assert_eq!(head.status, 200);
        assert_eq!(head.header("content-length"), Some("5000"));
        assert_eq!(head.header("accept-ranges"), Some("bytes"));
        assert!(head.body.is_empty());
    }

    #[test]
    fn a_part_of_a_file_is_served_when_a_range_is_asked_for() {
        let share = Share::new();
        let path = share.path("/1");
        let all = bytes(VIDEO);

        let part = share.get_range(&path, "bytes=10-19");
        assert_eq!(part.status, 206);
        assert_eq!(part.header("content-range"), Some("bytes 10-19/100000"));
        assert_eq!(part.header("content-length"), Some("10"));
        assert_eq!(part.body, all[10..20]);

        let rest = share.get_range(&path, "bytes=99990-");
        assert_eq!(
            rest.header("content-range"),
            Some("bytes 99990-99999/100000")
        );
        assert_eq!(rest.body, all[99_990..]);

        let last = share.get_range(&path, "bytes=-5");
        assert_eq!(last.body, all[99_995..]);

        // Past the end is cut to the end.
        let over = share.get_range(&path, "bytes=99998-200000");
        assert_eq!(over.body, all[99_998..]);

        for none in [
            "bytes=100000-",
            "bytes=5-2",
            "bytes=a-b",
            "lines=1-2",
            "bytes=1-2,5-6",
        ] {
            let reply = share.get_range(&path, none);
            assert_eq!(reply.status, 416, "{none}");
            assert_eq!(reply.header("content-range"), Some("bytes */100000"));
            assert!(reply.body.is_empty());
        }
    }

    #[test]
    fn only_the_first_device_with_the_code_is_admitted() {
        let share = Share::new();

        // A device without the code is refused and takes nobody's place.
        share.as_device(7);
        assert_eq!(share.get("/guess").status, 404);

        share.as_device(2);
        assert_eq!(share.get(&share.path("")).status, 200);

        // The second device has the code too, and gets nothing.
        share.as_device(7);
        for rest in ["", "/1", "/2/save"] {
            let reply = share.get(&share.path(rest));
            assert_eq!(reply.status, 404, "{rest}");
            assert_eq!(reply.text(), "Not found");
        }

        share.as_device(2);
        assert_eq!(share.get(&share.path("/1")).body, bytes(VIDEO));
    }

    #[test]
    fn a_device_from_outside_the_local_network_is_refused() {
        let dir = TempDir::new().unwrap();
        let file = dir.path().join("a.png");
        fs::write(&file, bytes(PICTURE)).unwrap();
        let outside: Who = Box::new(|_| IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9)));
        let server = Server::begin(vec![file], LOOPBACK, Options::default(), outside).unwrap();
        let (at, path) = server.address()["http://".len()..].split_once('/').unwrap();

        let mut stream = TcpStream::connect(at).unwrap();
        stream
            .write_all(format!("GET /{path} HTTP/1.1\r\n\r\n").as_bytes())
            .unwrap();
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).unwrap();

        assert_eq!(parse(&answer).unwrap().status, 404);
        assert_eq!(server.state(), State::Code);
    }

    #[test]
    fn the_card_follows_the_phone_from_the_code_to_saved() {
        let share = Share::new();
        assert_eq!(share.server.state(), State::Code);

        share.get(&share.path(""));
        assert_eq!(share.server.state(), State::Opened);

        // Playing a video on the page saves nothing.
        share.get(&share.path("/1"));
        assert_eq!(share.server.state(), State::Opened);

        share.get(&share.path("/2/save"));
        assert_eq!(
            share.server.state(),
            State::Saving {
                // 5,000 of 105,000 bytes.
                percent: 4,
                saved: 1,
                of: 2
            }
        );

        // Saving the same file again changes nothing.
        share.get(&share.path("/2/save"));
        assert!(matches!(
            share.server.state(),
            State::Saving {
                percent: 4,
                saved: 1,
                ..
            }
        ));

        share.get(&share.path("/1/save"));
        share.wait_for(State::Saved);
    }

    #[test]
    fn serving_stops_once_every_file_has_been_saved_whole() {
        let share = Share::new();

        share.get(&share.path("/1/save"));
        // One of two: still serving.
        assert_eq!(share.get(&share.path("")).status, 200);
        share.get(&share.path("/2/save"));

        share.wait_for(State::Saved);
        assert!(share.refuses_connections());
    }

    #[test]
    fn a_file_saved_in_parts_counts_once_all_of_it_was_sent() {
        let share = Share::with(&[("a.mp4", VIDEO)], Options::default());
        let path = share.path("/1/save");

        share.get_range(&path, "bytes=0-49999");
        assert_eq!(
            share.server.state(),
            State::Saving {
                percent: 50,
                saved: 0,
                of: 1
            }
        );
        // The same half again is not the other half.
        share.get_range(&path, "bytes=0-49999");
        assert!(matches!(
            share.server.state(),
            State::Saving { percent: 50, .. }
        ));

        share.get_range(&path, "bytes=50000-");
        share.wait_for(State::Saved);
    }

    fn short(lives: Duration) -> Options {
        Options {
            lives,
            ..Options::default()
        }
    }

    #[test]
    fn serving_stops_when_the_time_runs_out() {
        let share = Share::with(&[("a.mp4", VIDEO)], short(Duration::from_millis(300)));
        assert_eq!(share.get(&share.path("")).status, 200);

        share.wait_for(State::Expired);

        assert!(share.refuses_connections());
    }

    /// A file too big for the system to take whole before the phone
    /// reads it: nothing is written to disk for it.
    fn big(options: Options) -> (Share, u64) {
        let length = 256 * 1024 * 1024;
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("big.mp4");
        fs::File::create(&path).unwrap().set_len(length).unwrap();
        (Share::of(dir, vec![path], options), length)
    }

    /// Asks to save the big file and reads the answer's first megabyte.
    fn start_saving(share: &Share) -> TcpStream {
        let mut stream = share.connect().unwrap();
        let path = share.path("/1/save");
        stream
            .write_all(format!("GET {path} HTTP/1.1\r\n\r\n").as_bytes())
            .unwrap();
        let mut first = vec![0u8; 1024 * 1024];
        stream.read_exact(&mut first).unwrap();
        assert!(first.starts_with(b"HTTP/1.1 200 OK"));
        stream
    }

    /// Reads what is left of an answer, and says how many bytes came.
    fn read_rest(mut stream: TcpStream) -> u64 {
        let mut piece = vec![0u8; 1024 * 1024];
        let mut read = 0;
        loop {
            match stream.read(&mut piece) {
                Ok(0) | Err(_) => return read,
                Ok(got) => read += got as u64,
            }
        }
    }

    #[test]
    fn a_save_running_when_the_time_runs_out_is_finished() {
        let lives = Duration::from_millis(400);
        let (share, length) = big(short(lives));
        let stream = start_saving(&share);

        thread::sleep(lives * 2);
        // The time is up: nothing new is served, the save goes on.
        assert!(share.refuses_connections());
        assert!(matches!(
            share.server.state(),
            State::Saving {
                saved: 0,
                of: 1,
                ..
            }
        ));
        let rest = read_rest(stream);

        // All of the file came, after the answer's own first lines.
        assert!(rest + 1024 * 1024 > length, "{rest}");
        share.wait_for(State::Saved);
    }

    #[test]
    fn closing_the_card_stops_serving_at_once_and_cuts_a_save_off() {
        let (mut share, length) = big(Options::default());
        let stream = start_saving(&share);

        share.server.stop();

        assert!(share.refuses_connections());
        let rest = read_rest(stream);
        assert!(rest + 1024 * 1024 < length, "{rest}");
        assert_eq!(share.server.state(), State::Expired);
    }

    #[test]
    fn a_connection_that_does_not_say_what_it_wants_in_time_is_closed() {
        let options = Options {
            header_wait: Duration::from_millis(200),
            ..Options::default()
        };
        let share = Share::with(&[("a.mp4", VIDEO)], options);
        let mut stream = share.connect().unwrap();
        stream.write_all(b"GET /").unwrap();
        let started = Instant::now();

        let mut answer = Vec::new();
        let _ = stream.read_to_end(&mut answer);

        assert!(answer.is_empty());
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn at_most_eight_connections_are_served_at_once() {
        let share = Share::new();
        // Eight that say nothing hold every place for the header wait.
        let idle: Vec<TcpStream> = (0..MOST_CONNECTIONS)
            .map(|_| share.connect().unwrap())
            .collect();
        let started = Instant::now();
        while share.server.shared.connections.load(Ordering::SeqCst) < MOST_CONNECTIONS {
            assert!(started.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(5));
        }

        let ninth = share.ask(&format!("GET {} HTTP/1.1\r\n\r\n", share.path("")));
        assert!(ninth.is_none(), "the ninth connection was answered");

        // A place given back is taken by the next.
        for stream in &idle {
            let _ = stream.shutdown(Shutdown::Both);
        }
        let started = Instant::now();
        loop {
            let reply = share.ask(&format!("GET {} HTTP/1.1\r\n\r\n", share.path("")));
            if reply.is_some_and(|reply| reply.status == 200) {
                break;
            }
            assert!(started.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_name_in_a_header_cannot_end_the_header() {
        assert_eq!(plain_name("a \"b\"\r\nX: y é.mp4"), "a _b___X: y _.mp4");
        assert_eq!(percent_encoded("a b\r\né.mp4"), "a%20b%0D%0A%C3%A9.mp4");
    }
}
