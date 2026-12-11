//! What a site's test needs to run its step list against a page on loopback:
//! a headless browser that takes the same DevTools calls as the site window,
//! a small web server to mimic the site with, a real-time host and a video.
//!
//! See `site_browser::tests` in `upload_flow.rs` for a whole flow.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tungstenite::{Message, WebSocket};

use super::cdp::Cdp;
use super::driver::{Host, Shown};

/// Names a Chromium-family browser to run the tests in, when none of the
/// usual ones is installed.
pub const BROWSER_VARIABLE: &str = "SITE_TEST_BROWSER";

/// What keeps the test browser off the network: a test never reaches an
/// outside service. Its pages are served on `127.0.0.1`, so every other
/// host is made not to exist, and the browser's own calls home are
/// switched off besides.
const KEEPS_OFF_THE_NETWORK: &[&str] = &[
    "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
    "--disable-background-networking",
    "--disable-component-update",
    "--disable-sync",
    "--disable-default-apps",
    "--disable-domain-reliability",
    "--disable-features=OptimizationHints,MediaRouter,Translate",
    "--metrics-recording-only",
    "--no-pings",
];

/// A headless Chromium with one blank page. It is killed when dropped.
pub struct HeadlessBrowser {
    process: Child,
    port: u16,
    _profile: tempfile::TempDir,
}

impl HeadlessBrowser {
    /// Starts the browser. Its own language is German, so a test can tell
    /// that the driver asked the site for English.
    pub fn launch() -> Self {
        let browser = find_browser().unwrap_or_else(|| {
            panic!(
                "no Chromium-family browser to test a site's page in. Install Edge or Chrome, \
                 run `pnpm dlx playwright install chromium-headless-shell`, or set \
                 {BROWSER_VARIABLE} to one."
            )
        });
        let profile = tempfile::tempdir().unwrap();
        let mut process = Command::new(&browser)
            .arg("--headless")
            .arg("--remote-debugging-port=0")
            .arg(format!("--user-data-dir={}", profile.path().display()))
            .args(["--no-first-run", "--no-default-browser-check"])
            .args(["--disable-gpu", "--lang=de-DE", "--accept-lang=de-DE"])
            .args(KEEPS_OFF_THE_NETWORK)
            .arg("about:blank")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|e| panic!("cannot start {}: {e}", browser.display()));

        // The browser prints the port it chose on its error output.
        let stderr = BufReader::new(process.stderr.take().unwrap());
        let mut port = None;
        for line in stderr.lines().map_while(Result::ok) {
            if let Some(rest) = line.strip_prefix("DevTools listening on ws://") {
                port = rest
                    .split('/')
                    .next()
                    .and_then(|authority| authority.rsplit(':').next())
                    .and_then(|port| port.parse().ok());
                break;
            }
        }
        let port = port.unwrap_or_else(|| {
            let _ = process.kill();
            panic!("{} did not open a DevTools port", browser.display())
        });
        Self {
            process,
            port,
            _profile: profile,
        }
    }

    /// The browser's page, as the site window's page would be.
    pub fn page(&self) -> WebSocketCdp {
        let list = format!("http://127.0.0.1:{}/json/list", self.port);
        let targets: Value = ureq::get(&list)
            .call()
            .and_then(|mut reply| reply.body_mut().read_to_string())
            .map(|body| serde_json::from_str(&body).unwrap())
            .unwrap();
        let address = targets
            .as_array()
            .unwrap()
            .iter()
            .find(|target| target["type"] == "page")
            .and_then(|target| target["webSocketDebuggerUrl"].as_str())
            .expect("the browser has no page")
            .to_string();
        let stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let (socket, _) = tungstenite::client(address.as_str(), stream).unwrap();
        WebSocketCdp { socket, next_id: 0 }
    }
}

impl Drop for HeadlessBrowser {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// DevTools calls over the browser's debug port.
pub struct WebSocketCdp {
    socket: WebSocket<TcpStream>,
    next_id: u64,
}

impl Cdp for WebSocketCdp {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        let request = json!({ "id": id, "method": method, "params": params });
        self.socket
            .send(Message::text(request.to_string()))
            .map_err(|e| e.to_string())?;
        loop {
            let Message::Text(text) = self.socket.read().map_err(|e| e.to_string())? else {
                continue;
            };
            let reply: Value = serde_json::from_str(text.as_str()).map_err(|e| e.to_string())?;
            if reply["id"] != json!(id) {
                continue;
            }
            return match reply.get("error") {
                Some(error) => Err(error["message"].as_str().unwrap_or("failed").to_string()),
                None => Ok(reply["result"].clone()),
            };
        }
    }
}

fn find_browser() -> Option<PathBuf> {
    if let Some(named) = std::env::var_os(BROWSER_VARIABLE) {
        return Some(PathBuf::from(named));
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut candidates: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        for variable in ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"] {
            let Some(root) = std::env::var_os(variable).map(PathBuf::from) else {
                continue;
            };
            candidates.push(root.join(r"Microsoft\Edge\Application\msedge.exe"));
            candidates.push(root.join(r"Google\Chrome\Application\chrome.exe"));
        }
    } else if cfg!(target_os = "macos") {
        for app in [
            "Google Chrome.app/Contents/MacOS/Google Chrome",
            "Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "Chromium.app/Contents/MacOS/Chromium",
        ] {
            candidates.push(Path::new("/Applications").join(app));
        }
    } else {
        for name in [
            "google-chrome",
            "chromium",
            "chromium-browser",
            "microsoft-edge",
        ] {
            candidates.push(Path::new("/usr/bin").join(name));
        }
    }
    if let Some(found) = candidates.into_iter().find(|path| path.is_file()) {
        return Some(found);
    }
    // Playwright's download, newest first.
    let cache = if cfg!(target_os = "macos") {
        home?.join("Library/Caches/ms-playwright")
    } else if cfg!(windows) {
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("ms-playwright")
    } else {
        home?.join(".cache/ms-playwright")
    };
    let mut shells: Vec<PathBuf> = std::fs::read_dir(cache)
        .ok()?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("chromium_headless_shell-"))
        })
        .collect();
    shells.sort();
    shells.into_iter().rev().find_map(|folder| {
        std::fs::read_dir(folder)
            .ok()?
            .filter_map(|entry| Some(entry.ok()?.path()))
            .flat_map(|platform| {
                ["chrome-headless-shell", "chrome-headless-shell.exe"].map(|exe| platform.join(exe))
            })
            .find(|path| path.is_file())
    })
}

/// A request a [`Server`] received.
#[derive(Debug, Clone)]
pub struct Request {
    pub method: String,
    /// The path with its query.
    pub path: String,
    /// Header names in lower case.
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

/// What a [`Server`] answers with.
pub struct Reply {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn html(body: &str) -> Self {
        Self {
            status: 200,
            content_type: "text/html; charset=utf-8",
            body: body.as_bytes().to_vec(),
        }
    }

    pub fn empty() -> Self {
        Self {
            status: 200,
            content_type: "text/plain",
            body: Vec::new(),
        }
    }

    pub fn not_found() -> Self {
        Self {
            status: 404,
            ..Self::empty()
        }
    }
}

/// A web server on loopback that answers with `respond` and keeps every
/// request, for a test to mimic a site with.
pub struct Server {
    address: SocketAddr,
    requests: Arc<Mutex<Vec<Request>>>,
}

impl Server {
    pub fn start(respond: impl Fn(&Request) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let respond = Arc::new(respond);
        let kept = requests.clone();
        // The thread ends with the test process.
        std::thread::spawn(move || {
            for stream in listener.incoming().map_while(Result::ok) {
                let (kept, respond) = (kept.clone(), respond.clone());
                std::thread::spawn(move || {
                    let _ = serve(stream, &kept, respond.as_ref());
                });
            }
        });
        Self { address, requests }
    }

    /// The host a test's `Site` has, such as `127.0.0.1:50123`.
    pub fn host(&self) -> String {
        self.address.to_string()
    }

    pub fn address(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }

    /// Every request so far whose path starts with `path`.
    pub fn requests(&self, path: &str) -> Vec<Request> {
        let requests = self.requests.lock().unwrap();
        requests
            .iter()
            .filter(|request| request.path.starts_with(path))
            .cloned()
            .collect()
    }
}

fn serve(
    stream: TcpStream,
    kept: &Mutex<Vec<Request>>,
    respond: &dyn Fn(&Request) -> Reply,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let (Some(method), Some(path)) = (parts.next(), parts.next()) else {
        return Ok(());
    };
    let (method, path) = (method.to_string(), path.to_string());
    let mut headers = HashMap::new();
    loop {
        let mut header = String::new();
        reader.read_line(&mut header)?;
        let Some((name, value)) = header.trim_end().split_once(':') else {
            break;
        };
        headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
    }
    let length = headers
        .get("content-length")
        .and_then(|length| length.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    let request = Request {
        method,
        path,
        headers,
        body,
    };
    let reply = respond(&request);
    kept.lock().unwrap().push(request);

    let mut stream = stream;
    write!(
        stream,
        "HTTP/1.1 {} OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reply.status,
        reply.content_type,
        reply.body.len()
    )?;
    stream.write_all(&reply.body)?;
    stream.flush()
}

/// A host on the real clock that is never cancelled and keeps what the
/// driver asked of the window.
#[derive(Default)]
pub struct RealHost {
    started: Option<Instant>,
    /// Extra time the clock jumps on every sleep, for a test that waits out
    /// a step's time limit.
    pub hurry: Duration,
    hurried: Duration,
    pub window: Vec<Option<Shown>>,
    pub steps: Vec<&'static str>,
}

impl Host for RealHost {
    fn now(&mut self) -> Duration {
        self.started.get_or_insert_with(Instant::now).elapsed() + self.hurried
    }

    fn sleep(&mut self, duration: Duration) {
        std::thread::sleep(duration);
        self.hurried += self.hurry;
    }

    fn cancelled(&mut self) -> bool {
        false
    }

    fn show(&mut self, why: Shown) {
        self.window.push(Some(why));
    }

    fn keep_off_screen(&mut self) {
        self.window.push(None);
    }

    fn step(&mut self, name: &'static str) {
        self.steps.push(name);
    }
}

/// Writes a one-second video into `folder` and returns its path.
///
/// It is made with the `ffmpeg` command when there is one. Without it, the
/// file is the smallest MP4 that is still an MP4: its boxes and no frames.
/// The media crate (#25) can take this over once it is merged.
pub fn test_video(folder: &Path) -> PathBuf {
    let path = folder.join("clip.mp4");
    let made = Command::new("ffmpeg")
        .args(["-loglevel", "error", "-y", "-f", "lavfi"])
        .args(["-i", "testsrc=duration=1:size=320x240:rate=30"])
        .args(["-c:v", "mpeg4", "-movflags", "+faststart"])
        .arg(&path)
        .stdin(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    if !made {
        std::fs::write(&path, bare_mp4()).unwrap();
    }
    path
}

/// An MP4 with a file type box, a movie header and no tracks.
fn bare_mp4() -> Vec<u8> {
    fn boxed(kind: &[u8; 4], content: &[u8]) -> Vec<u8> {
        let mut bytes = (8 + content.len() as u32).to_be_bytes().to_vec();
        bytes.extend_from_slice(kind);
        bytes.extend_from_slice(content);
        bytes
    }
    let mut header = vec![0; 100];
    header[12..16].copy_from_slice(&1000u32.to_be_bytes()); // time scale
    header[20..24].copy_from_slice(&0x0001_0000u32.to_be_bytes()); // rate 1.0
    header[24..26].copy_from_slice(&0x0100u16.to_be_bytes()); // volume 1.0
    for (at, value) in [(36, 0x0001_0000u32), (52, 0x0001_0000), (68, 0x4000_0000)] {
        header[at..at + 4].copy_from_slice(&value.to_be_bytes()); // unity matrix
    }
    header[96..100].copy_from_slice(&1u32.to_be_bytes()); // next track id
    let mut file = boxed(b"ftyp", b"isom\0\0\x02\0isomiso2mp41");
    file.extend(boxed(b"moov", &boxed(b"mvhd", &header)));
    file.extend(boxed(b"mdat", &[]));
    file
}
