//! Linux: the player's audio comes from a server inside Lake.
//!
//! WebKitGTK's media player plays nothing from Tauri's asset protocol (it
//! takes `http`, `https` and `file` only), so on Linux the `<audio>` element
//! is given an `http://127.0.0.1` URL instead. The server listens on this
//! computer only, on a port the system picks, and answers only a request
//! that carries the secret made at start and names a file inside the
//! folders it was allowed: the ones the asset protocol is allowed.
//!
//! A protected library (docs/VAULT.md) has no file the server could send:
//! its recordings are locked. Once such a library is unlocked the server is
//! given a way to ask Lake for a memory's audio (`serve_memories`), and
//! sends it from Lake's memory under an address of its own.

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

/// The name of the page's global that holds the server's address.
const GLOBAL: &str = "__LAKE_MEDIA__";
/// The longest request head read; ours are a few hundred bytes.
const MAX_HEAD: usize = 8192;
/// How long a request's head may take to arrive. The webview's comes at
/// once; short, so a connection that sends nothing holds its place briefly.
const HEAD_TIME: Duration = Duration::from_secs(2);
/// Requests answered at once; a player holds one or two. More are dropped,
/// so nobody on this computer can use up Lake's threads or open files. A
/// program here that keeps opening connections can still keep audio from
/// playing; it can read nothing.
const MAX_AT_ONCE: usize = 32;
/// How often `start_retrying` tries, and how long it waits between tries.
/// Lake's start is held up by at most four waits, and only when a try fails.
const START_TRIES: usize = 5;
const START_WAIT: Duration = Duration::from_millis(200);
/// What follows the secret in the URL of a memory's audio, before its id.
/// A file's URL goes on with `/`, so the two cannot be taken for each other.
const MEMORY: &str = ".memory/";

/// Gives a memory's audio as a WAV file's bytes, by the memory's id.
type Memories = dyn Fn(&str) -> Option<Arc<Vec<u8>>> + Send + Sync;

pub struct MediaServer {
    /// `http://127.0.0.1:<port>/<secret>`; a file's URL is this and its path.
    base: String,
    roots: Arc<RwLock<Vec<PathBuf>>>,
    memories: Arc<RwLock<Option<Box<Memories>>>>,
    /// How many requests are being answered now.
    #[cfg(test)]
    busy: Arc<AtomicUsize>,
}

/// What a request asks for.
enum Asked {
    File(PathBuf, std::fs::File, u64),
    Memory(Arc<Vec<u8>>),
}

impl MediaServer {
    /// `start`, tried again a few times when it fails: without the server
    /// nothing plays until Lake is opened again, and what a start needs (a
    /// free port, an open file) can be short for a moment.
    pub fn start_retrying() -> io::Result<Self> {
        retrying(START_TRIES, START_WAIT, Self::start)
    }

    /// Starts listening. Nothing is served until `allow` names a folder.
    pub fn start() -> io::Result<Self> {
        let mut secret = [0u8; 16];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut secret)?;
        let secret: String = secret.iter().map(|b| format!("{b:02x}")).collect();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let host = format!("127.0.0.1:{}", listener.local_addr()?.port());
        let roots = Arc::new(RwLock::new(Vec::new()));
        let memories = Arc::new(RwLock::new(None));
        let busy = Arc::new(AtomicUsize::new(0));
        let server = MediaServer {
            base: format!("http://{host}/{secret}"),
            roots: roots.clone(),
            memories: memories.clone(),
            #[cfg(test)]
            busy: busy.clone(),
        };
        let prefix = format!("/{secret}");
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else {
                    // out of open files, say: wait, do not spin
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                };
                if busy.fetch_add(1, Ordering::SeqCst) >= MAX_AT_ONCE {
                    busy.fetch_sub(1, Ordering::SeqCst);
                    continue;
                }
                let (host, prefix, roots) = (host.clone(), prefix.clone(), roots.clone());
                let (busy, memories) = (busy.clone(), memories.clone());
                std::thread::spawn(move || {
                    let _ = answer(stream, &host, &prefix, &roots, &memories);
                    busy.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        Ok(server)
    }

    /// Lets the server send the files inside `dirs`, links followed. A
    /// folder may be made later: the player's copies are.
    pub fn allow(&self, dirs: &[PathBuf]) {
        let mut roots = self.roots.write().unwrap_or_else(|e| e.into_inner());
        roots.extend(dirs.iter().cloned());
    }

    /// Lets the server send the audio `memories` gives for a memory's id,
    /// at `<base>.memory/<id>`. For a protected library, whose recordings
    /// are no files the server could send.
    pub fn serve_memories(
        &self,
        memories: impl Fn(&str) -> Option<Arc<Vec<u8>>> + Send + Sync + 'static,
    ) {
        let mut slot = self.memories.write().unwrap_or_else(|e| e.into_inner());
        *slot = Some(Box::new(memories));
    }

    /// Tells every page of the app where the server is, before the page's
    /// own scripts run.
    pub fn plugin<R: tauri::Runtime>(&self) -> tauri::plugin::TauriPlugin<R> {
        let base = serde_json::to_string(&self.base).expect("a string");
        tauri::plugin::Builder::new("lake-media")
            .js_init_script(format!(
                "Object.defineProperty(window, '{GLOBAL}', {{ value: {base} }});"
            ))
            .build()
    }
}

/// What `start` gives, asked up to `tries` times with `wait` between; the
/// last failure when none succeeds.
fn retrying<T>(
    tries: usize,
    wait: Duration,
    mut start: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    let mut tried = 1;
    loop {
        match start() {
            Err(e) if tried < tries => {
                tracing::warn!("the audio server did not start (try {tried} of {tries}): {e}");
                tried += 1;
                std::thread::sleep(wait);
            }
            result => return result,
        }
    }
}

/// Reads one request and answers it. Every refusal looks the same.
fn answer(
    stream: TcpStream,
    host: &str,
    prefix: &str,
    roots: &RwLock<Vec<PathBuf>>,
    memories: &RwLock<Option<Box<Memories>>>,
) -> io::Result<()> {
    let Some(head) = request_head(&stream)? else {
        return Ok(());
    };
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap_or_default();
    let (mut asked_host, mut range) = (None, None);
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            match name.to_ascii_lowercase().as_str() {
                "host" => asked_host = Some(value.trim().to_string()),
                "range" => range = Some(value.trim().to_string()),
                _ => {}
            }
        }
    }
    let mut parts = first.split(' ');
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let head = method == "HEAD";
    // a page elsewhere that points a name of its own at this computer sends
    // that name as the host
    let asked = (asked_host.as_deref() == Some(host) && (head || method == "GET"))
        .then(|| {
            asked_memory(target, prefix, memories).or_else(|| asked_file(target, prefix, roots))
        })
        .flatten();
    let Some(asked) = asked else {
        return refuse(stream, "404 Not Found", "");
    };
    let (len, kind) = match &asked {
        Asked::File(path, _, len) => (*len, content_type(path)),
        Asked::Memory(wav) => (wav.len() as u64, "audio/wav"),
    };
    let (status, start, count) = match range.as_deref().map(|r| byte_range(r, len)) {
        Some(Some(Some((start, end)))) => ("206 Partial Content", start, end - start + 1),
        Some(Some(None)) => {
            return refuse(
                stream,
                "416 Range Not Satisfiable",
                &format!("Content-Range: bytes */{len}\r\n"),
            )
        }
        _ => ("200 OK", 0, len),
    };
    let content_range = if status.starts_with("206") {
        format!(
            "Content-Range: bytes {start}-{}/{len}\r\n",
            start + count - 1
        )
    } else {
        String::new()
    };
    let mut stream = stream;
    // no-store: the webview keeps no copy of a recording
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {count}\r\nAccept-Ranges: bytes\r\n{content_range}Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n"
    )?;
    if head {
        return Ok(());
    }
    match asked {
        Asked::File(_, mut file, _) => {
            file.seek(SeekFrom::Start(start))?;
            // no write timeout: WebKitGTK (2.52) takes an answer cut short
            // as the recording's end, and drops a connection it has no use for
            io::copy(&mut file.take(count), &mut stream)?;
        }
        Asked::Memory(wav) => {
            stream.write_all(&wav[start as usize..(start + count) as usize])?;
        }
    }
    Ok(())
}

/// A request's head, up to its empty line. `None` when it is too long or
/// too slow: such a request gets no answer.
fn request_head(mut stream: &TcpStream) -> io::Result<Option<String>> {
    let deadline = Instant::now() + HEAD_TIME;
    let mut head = Vec::new();
    let mut buf = [0u8; 1024];
    loop {
        if let Some(end) = head.windows(4).position(|w| w == b"\r\n\r\n") {
            return Ok(Some(String::from_utf8_lossy(&head[..end]).into_owned()));
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if head.len() > MAX_HEAD || left.is_zero() {
            return Ok(None);
        }
        stream.set_read_timeout(Some(left))?;
        match stream.read(&mut buf)? {
            0 => return Ok(None),
            n => head.extend_from_slice(&buf[..n]),
        }
    }
}

/// The webview asks the server itself, whatever proxy this computer is set
/// to use: a proxy would be sent the secret and the file's path, and could
/// not reach the server anyway. The page loads nothing from elsewhere.
pub fn bypass_proxy(context: &webkit2gtk::WebContext) {
    use webkit2gtk::{NetworkProxyMode, WebContextExt, WebsiteDataManagerExt};
    match context.website_data_manager() {
        Some(data) => data.set_network_proxy_settings(NetworkProxyMode::NoProxy, None),
        None => tracing::warn!("audio may not play behind a proxy: no WebKit data manager"),
    }
}

/// `bypass_proxy` for every window of the app.
pub fn bypass_proxy_in<R: tauri::Runtime>(app: &tauri::App<R>) {
    use tauri::Manager;
    use webkit2gtk::WebViewExt;
    for window in app.webview_windows().values() {
        let asked = window.with_webview(|webview| match webview.inner().context() {
            Some(context) => bypass_proxy(&context),
            None => tracing::warn!("audio may not play behind a proxy: no WebKit context"),
        });
        if let Err(e) = asked {
            tracing::warn!("audio may not play behind a proxy: {e}");
        }
    }
}

fn refuse(mut stream: TcpStream, status: &str, headers: &str) -> io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: 0\r\n{headers}Connection: close\r\n\r\n"
    )
}

/// The file a request target names, when it carries the secret and the file
/// is inside an allowed folder once its links are followed.
fn asked_file(target: &str, prefix: &str, roots: &RwLock<Vec<PathBuf>>) -> Option<Asked> {
    asked_file_after(target, prefix, roots, |_| ())
}

/// `asked_file`, with `checked` run between the check of the path and its
/// opening: a test changes the file there.
fn asked_file_after(
    target: &str,
    prefix: &str,
    roots: &RwLock<Vec<PathBuf>>,
    checked: impl FnOnce(&Path),
) -> Option<Asked> {
    let target = target.split(['?', '#']).next()?;
    let (secret, path) = target.split_at_checked(prefix.len())?;
    if !same(secret.as_bytes(), prefix.as_bytes()) || !path.starts_with('/') {
        return None;
    }
    let path = PathBuf::from(std::ffi::OsString::from_vec(unescaped(path)?));
    let path = std::fs::canonicalize(path).ok()?;
    let roots = roots.read().unwrap_or_else(|e| e.into_inner());
    let roots = roots.iter().filter_map(|r| std::fs::canonicalize(r).ok());
    let roots: Vec<PathBuf> = roots.collect();
    if !roots.iter().any(|r| path.starts_with(r)) {
        return None;
    }
    checked(&path);
    let file = open_inside(&path, &roots)?;
    let meta = file.metadata().ok()?;
    meta.is_file().then(|| Asked::File(path, file, meta.len()))
}

/// The audio of the memory a request target names, when it carries the
/// secret and the server was given memories to ask (`serve_memories`).
fn asked_memory(
    target: &str,
    prefix: &str,
    memories: &RwLock<Option<Box<Memories>>>,
) -> Option<Asked> {
    let target = target.split(['?', '#']).next()?;
    let (secret, rest) = target.split_at_checked(prefix.len())?;
    if !same(secret.as_bytes(), prefix.as_bytes()) {
        return None;
    }
    let id = rest.strip_prefix(MEMORY)?;
    let memories = memories.read().unwrap_or_else(|e| e.into_inner());
    memories.as_ref()?(id).map(Asked::Memory)
}

/// Opens `path`, which was just checked to be inside `roots`, if the file
/// that opens still is: a link may have taken its place since the check.
fn open_inside(path: &Path, roots: &[PathBuf]) -> Option<std::fs::File> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    // where an open file or folder really is; the folders are asked the same
    // way, so both are spelled as the disk spells them
    let real = |f: &std::fs::File| std::fs::read_link(format!("/proc/self/fd/{}", f.as_raw_fd()));
    // not waiting: a pipe opens only when something writes to it, and the
    // request would hold its place until then
    let mut open = std::fs::OpenOptions::new();
    let file = open.read(true).custom_flags(libc::O_NONBLOCK);
    let file = file.open(path).ok()?;
    let at = match real(&file) {
        Ok(at) => at,
        Err(e) => {
            static TOLD: std::sync::Once = std::sync::Once::new();
            TOLD.call_once(|| tracing::warn!("no file plays: /proc/self/fd is not read: {e}"));
            return None;
        }
    };
    let mut roots = roots
        .iter()
        .filter_map(|r| real(&std::fs::File::open(r).ok()?).ok());
    if !roots.any(|r| at.starts_with(r)) || !file.metadata().ok()?.is_file() {
        return None;
    }
    // the same file, opened again to be read as usual, so that no disk can
    // answer a read with "later" and cut a recording short
    std::fs::File::open(format!("/proc/self/fd/{}", file.as_raw_fd())).ok()
}

/// Whether two byte strings are equal, in a time that does not tell how
/// much of a guessed secret was right.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

/// A URL path with its `%XX` escapes turned back into bytes.
fn unescaped(path: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(path.len());
    let mut bytes = path.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hex = [bytes.next()?, bytes.next()?];
            let hex = std::str::from_utf8(&hex).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
        } else {
            out.push(b);
        }
    }
    Some(out)
}

/// The first and last byte a `Range` header asks for, of a file `len` long.
/// `None`: not a range this server reads, send the whole file.
/// `Some(None)`: a range the file does not have.
fn byte_range(header: &str, len: u64) -> Option<Option<(u64, u64)>> {
    let (start, end) = header.strip_prefix("bytes=")?.split_once('-')?;
    let last = len.checked_sub(1);
    let range = match (start.trim(), end.trim()) {
        // the last n bytes
        ("", n) => {
            let n: u64 = n.parse().ok()?;
            last.filter(|_| n > 0)
                .map(|last| (len.saturating_sub(n), last))
        }
        (start, end) => {
            let start: u64 = start.parse().ok()?;
            let end = match end {
                "" => u64::MAX,
                end => end.parse().ok()?,
            };
            last.filter(|last| start <= *last && start <= end)
                .map(|last| (start, end.min(last)))
        }
    };
    Some(range)
}

fn content_type(path: &Path) -> &'static str {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    match ext.to_ascii_lowercase().as_str() {
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "mp3" => "audio/mpeg",
        "m4a" | "mp4" | "aac" => "audio/mp4",
        "ogg" | "opus" => "audio/ogg",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder the server is allowed, with `a clip #1 é%.wav` in it, and a
    /// file beside the folder that it is not allowed.
    struct Fixture {
        _tmp: tempfile::TempDir,
        server: MediaServer,
        clip: PathBuf,
        other: PathBuf,
    }

    fn fixture(bytes: &[u8]) -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("Lake");
        std::fs::create_dir_all(&lib).unwrap();
        let clip = lib.join("a clip #1 é%.wav");
        let other = tmp.path().join("taxes.wav");
        std::fs::write(&clip, bytes).unwrap();
        std::fs::write(&other, bytes).unwrap();
        let server = MediaServer::start().unwrap();
        server.allow(&[lib]);
        Fixture {
            _tmp: tmp,
            server,
            clip,
            other,
        }
    }

    /// A path as the UI's `mediaUrl` escapes it.
    fn escaped(path: &Path) -> String {
        path.to_str()
            .unwrap()
            .bytes()
            .map(|b| match b {
                b'/' | b'.' | b'-' | b'_' | b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' => {
                    (b as char).to_string()
                }
                b => format!("%{b:02X}"),
            })
            .collect()
    }

    fn url(server: &MediaServer, path: &Path) -> String {
        format!("{}{}", server.base, escaped(path))
    }

    /// Sends `method url` with `headers` and gives back the status line, the
    /// response's headers and its body.
    fn ask(method: &str, url: &str, headers: &str) -> (String, String, Vec<u8>) {
        let rest = url.strip_prefix("http://").unwrap();
        let (host, target) = rest.split_at(rest.find('/').unwrap());
        let headers = if headers.contains("Host:") {
            headers.to_string()
        } else {
            format!("Host: {host}\r\n{headers}")
        };
        let mut stream = TcpStream::connect(host).unwrap();
        write!(stream, "{method} {target} HTTP/1.1\r\n{headers}\r\n").unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).unwrap();
        let split = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8_lossy(&response[..split]).to_string();
        let (status, headers) = head.split_once("\r\n").unwrap_or((&head, ""));
        (
            status.to_string(),
            headers.to_string(),
            response[split + 4..].to_vec(),
        )
    }

    #[test]
    fn a_file_in_an_allowed_folder_is_sent_whole_or_in_part() {
        let f = fixture(b"0123456789");
        let url = url(&f.server, &f.clip);
        let (status, headers, body) = ask("GET", &url, "");
        assert_eq!(status, "HTTP/1.1 200 OK");
        assert_eq!(body, b"0123456789");
        assert!(headers.contains("Content-Type: audio/wav"), "{headers}");
        assert!(headers.contains("Cache-Control: no-store"), "{headers}");

        let (status, headers, body) = ask("GET", &url, "Range: bytes=2-5\r\n");
        assert_eq!(status, "HTTP/1.1 206 Partial Content");
        assert_eq!(body, b"2345");
        assert!(headers.contains("Content-Range: bytes 2-5/10"), "{headers}");
        // as the webview asks after a seek
        assert_eq!(ask("GET", &url, "Range: bytes=7-\r\n").2, b"789");
        assert_eq!(ask("GET", &url, "Range: bytes=-3\r\n").2, b"789");
        assert_eq!(ask("GET", &url, "Range: bytes=8-99\r\n").2, b"89");
        let (status, headers, _) = ask("GET", &url, "Range: bytes=10-\r\n");
        assert_eq!(status, "HTTP/1.1 416 Range Not Satisfiable");
        assert!(headers.contains("Content-Range: bytes */10"), "{headers}");

        let (status, headers, body) = ask("HEAD", &url, "");
        assert_eq!(status, "HTTP/1.1 200 OK");
        assert!(headers.contains("Content-Length: 10"), "{headers}");
        assert!(body.is_empty());
    }

    #[test]
    fn nothing_else_is_sent() {
        let f = fixture(b"0123456789");
        let good = url(&f.server, &f.clip);
        let refused = |method: &str, url: &str, headers: &str| {
            let (status, _, body) = ask(method, url, headers);
            assert_eq!(status, "HTTP/1.1 404 Not Found", "{method} {url} {headers}");
            assert!(body.is_empty());
        };
        // a file outside the folder, by its name, by a climb and by a link
        refused("GET", &url(&f.server, &f.other), "");
        let lib = f.clip.parent().unwrap();
        refused(
            "GET",
            &format!("{}{}/../taxes.wav", f.server.base, escaped(lib)),
            "",
        );
        std::os::unix::fs::symlink(&f.other, lib.join("out.wav")).unwrap();
        refused("GET", &url(&f.server, &lib.join("out.wav")), "");
        // a folder, a file that is not there
        refused("GET", &url(&f.server, lib), "");
        refused("GET", &url(&f.server, &lib.join("none.wav")), "");
        // without the secret, or with another
        let (start, path) = good.split_at(f.server.base.len());
        let port = &start[..start.rfind('/').unwrap()];
        refused("GET", &format!("{port}{path}"), "");
        refused("GET", &format!("{port}/{}{path}", "0".repeat(32)), "");
        // asked for under another name, or to change something
        refused("GET", &good, "Host: evil.example\r\n");
        refused("POST", &good, "");
        refused("DELETE", &good, "");
        // and the file is still there, and still served
        assert_eq!(ask("GET", &good, "").2, b"0123456789");
    }

    #[test]
    fn a_link_put_in_a_file_s_place_after_the_check_is_not_followed_out() {
        let f = fixture(b"0123456789");
        let prefix = &f.server.base[f.server.base.rfind('/').unwrap()..];
        let target = format!("{prefix}{}", escaped(&f.clip));
        let roots = &f.server.roots;
        let Some(Asked::File(_, file, _)) = asked_file_after(&target, prefix, roots, |_| ()) else {
            panic!("the clip was refused");
        };
        // it is read as usual: its reads wait
        let info = format!(
            "/proc/self/fdinfo/{}",
            std::os::fd::AsRawFd::as_raw_fd(&file)
        );
        let info = std::fs::read_to_string(info).unwrap();
        let flags = info.lines().find_map(|l| l.strip_prefix("flags:")).unwrap();
        let flags = i32::from_str_radix(flags.trim(), 8).unwrap();
        assert_eq!(flags & libc::O_NONBLOCK, 0, "{flags:o}");
        // the path passed the check as a file; now it is a link out
        let swap = |checked: &Path| {
            std::fs::remove_file(checked).unwrap();
            std::os::unix::fs::symlink(&f.other, checked).unwrap();
        };
        assert!(asked_file_after(&target, prefix, roots, swap).is_none());
    }

    #[test]
    fn a_pipe_in_an_allowed_folder_is_refused_at_once() {
        let f = fixture(b"0123456789");
        let pipe = f.clip.with_file_name("pipe.wav");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        let rest = url(&f.server, &pipe);
        let rest = rest.strip_prefix("http://").unwrap();
        let (host, target) = rest.split_at(rest.find('/').unwrap());
        let head = format!("GET {target} HTTP/1.1\r\nHost: {host}\r\n\r\n");
        // nothing writes to the pipe: an open that waited would never answer
        let (answer, _) = unanswered(host, head.as_bytes());
        assert!(answer.starts_with(b"HTTP/1.1 404"), "{answer:?}");
    }

    #[test]
    fn nothing_is_sent_before_a_folder_is_allowed() {
        let tmp = tempfile::tempdir().unwrap();
        let clip = tmp.path().join("clip.wav");
        std::fs::write(&clip, b"x").unwrap();
        let server = MediaServer::start().unwrap();
        assert_eq!(
            ask("GET", &url(&server, &clip), "").0,
            "HTTP/1.1 404 Not Found"
        );
        server.allow(&[tmp.path().to_path_buf()]);
        assert_eq!(ask("GET", &url(&server, &clip), "").2, b"x");
    }

    #[test]
    fn the_audio_of_a_memory_is_sent_from_memory_once_the_server_may_ask_for_it() {
        let f = fixture(b"a file");
        let held = format!("{}{MEMORY}m1", f.server.base);
        // nothing before the server is given memories to ask
        assert_eq!(ask("GET", &held, "").0, "HTTP/1.1 404 Not Found");
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = asked.clone();
        f.server.serve_memories(move |id| {
            seen.lock().unwrap().push(id.to_string());
            (id == "m1").then(|| Arc::new(b"0123456789".to_vec()))
        });
        let (status, headers, body) = ask("GET", &held, "");
        assert_eq!(status, "HTTP/1.1 200 OK");
        assert_eq!(body, b"0123456789");
        assert!(headers.contains("Content-Type: audio/wav"), "{headers}");
        assert!(headers.contains("Content-Length: 10"), "{headers}");
        assert!(headers.contains("Cache-Control: no-store"), "{headers}");
        // in parts, as the webview asks
        let (status, headers, body) = ask("GET", &held, "Range: bytes=2-5\r\n");
        assert_eq!(status, "HTTP/1.1 206 Partial Content");
        assert_eq!(body, b"2345");
        assert!(headers.contains("Content-Range: bytes 2-5/10"), "{headers}");
        assert_eq!(ask("GET", &held, "Range: bytes=7-\r\n").2, b"789");
        assert_eq!(ask("GET", &held, "Range: bytes=-3\r\n").2, b"789");
        let (status, headers, _) = ask("GET", &held, "Range: bytes=10-\r\n");
        assert_eq!(status, "HTTP/1.1 416 Range Not Satisfiable");
        assert!(headers.contains("Content-Range: bytes */10"), "{headers}");
        let (status, headers, body) = ask("HEAD", &held, "");
        assert_eq!(status, "HTTP/1.1 200 OK");
        assert!(headers.contains("Content-Length: 10"), "{headers}");
        assert!(body.is_empty());

        // a memory Lake does not give, and the same without the secret,
        // with another, or from a page that reached the server by a name
        // of its own: none of the last three is even asked of Lake
        let refused = |at: &str, headers: &str| {
            let (status, _, body) = ask("GET", at, headers);
            assert_eq!(status, "HTTP/1.1 404 Not Found", "{at} {headers}");
            assert!(body.is_empty());
        };
        refused(&format!("{}{MEMORY}m2", f.server.base), "");
        asked.lock().unwrap().clear();
        let port = &f.server.base[..f.server.base.rfind('/').unwrap()];
        refused(&format!("{port}/{MEMORY}m1"), "");
        refused(&format!("{port}/{}{MEMORY}m1", "0".repeat(32)), "");
        refused(&held, "Host: evil.example\r\n");
        assert!(asked.lock().unwrap().is_empty());
        // files are sent as before
        assert_eq!(ask("GET", &url(&f.server, &f.clip), "").2, b"a file");
    }

    #[test]
    fn a_folder_made_after_it_was_allowed_is_served() {
        let tmp = tempfile::tempdir().unwrap();
        let playback = tmp.path().join("playback");
        let server = MediaServer::start().unwrap();
        server.allow(std::slice::from_ref(&playback));
        std::fs::create_dir(&playback).unwrap();
        std::fs::write(playback.join("copy.wav"), b"x").unwrap();
        assert_eq!(
            ask("GET", &url(&server, &playback.join("copy.wav")), "").2,
            b"x"
        );
    }

    #[test]
    fn a_request_that_never_ends_gets_no_answer_and_does_not_stop_the_next() {
        let f = fixture(b"0123456789");
        let host = f.server.base["http://".len()..].split('/').next().unwrap();
        let mut long = TcpStream::connect(host).unwrap();
        // the server may hang up before all of it is written
        let _ = long.write_all(&vec![b'a'; MAX_HEAD * 2]);
        let mut answer = Vec::new();
        let _ = long.read_to_end(&mut answer);
        assert!(answer.is_empty());
        assert_eq!(ask("GET", &url(&f.server, &f.clip), "").2, b"0123456789");
    }

    /// What a connection that sent `sent` reads back before the server
    /// hangs up, and how long that took.
    fn unanswered(host: &str, sent: &[u8]) -> (Vec<u8>, Duration) {
        let start = Instant::now();
        let mut stream = TcpStream::connect(host).unwrap();
        stream.write_all(sent).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(8)))
            .unwrap();
        let mut answer = Vec::new();
        let _ = stream.read_to_end(&mut answer);
        (answer, start.elapsed())
    }

    #[test]
    fn a_request_whose_head_is_slow_is_dropped() {
        let f = fixture(b"0123456789");
        let host = f.server.base["http://".len()..].split('/').next().unwrap();
        let (answer, took) = unanswered(host, b"GET /x HTTP/1.1\r\n");
        assert!(answer.is_empty());
        // HEAD_TIME is two seconds; the read above gives up at eight
        assert!(took < Duration::from_secs(5), "{took:?}");
    }

    #[test]
    fn no_more_than_the_limit_are_answered_at_once() {
        let f = fixture(b"0123456789");
        let host = f.server.base["http://".len()..].split('/').next().unwrap();
        // these send nothing, so each holds a place until its head is late
        let held: Vec<_> = (0..MAX_AT_ONCE)
            .map(|_| TcpStream::connect(host).unwrap())
            .collect();
        // connections are taken in order, so all of them are ahead of this one
        let head = format!("GET /x HTTP/1.1\r\nHost: {host}\r\n\r\n");
        let (answer, _) = unanswered(host, head.as_bytes());
        assert!(answer.is_empty(), "one past the limit was answered");
        drop(held);
        // the places come back
        let deadline = Instant::now() + Duration::from_secs(5);
        while unanswered(host, head.as_bytes()).0.is_empty() {
            assert!(Instant::now() < deadline, "the server stopped answering");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn a_start_that_fails_is_tried_again_a_few_times() {
        let wait = Duration::from_millis(1);
        // the third try succeeds: no more are made
        let mut asked = 0;
        let started = retrying(5, wait, || {
            asked += 1;
            if asked < 3 {
                Err(io::Error::other(format!("no port, try {asked}")))
            } else {
                Ok(asked)
            }
        });
        assert_eq!((started.unwrap(), asked), (3, 3));
        // none succeeds: it stops at the limit and gives the last failure
        let mut asked = 0;
        let failed: io::Result<()> = retrying(5, wait, || {
            asked += 1;
            Err(io::Error::other(format!("no port, try {asked}")))
        });
        assert_eq!(failed.unwrap_err().to_string(), "no port, try 5");
        assert_eq!(asked, 5);
        // and the real server starts through it
        assert!(MediaServer::start_retrying().is_ok());
    }

    #[test]
    fn each_start_has_its_own_secret() {
        let (a, b) = (MediaServer::start().unwrap(), MediaServer::start().unwrap());
        let secret = |s: &MediaServer| s.base.rsplit('/').next().unwrap().to_string();
        assert_eq!(secret(&a).len(), 32);
        assert_ne!(secret(&a), secret(&b));
    }

    // The rest opens a real WebKitGTK webview.

    use gtk::prelude::*;
    use webkit2gtk::{SecurityManagerExt, URISchemeRequestExt, WebContextExt, WebViewExt};

    /// The page plays what `SRC` evaluates to and reports in its title.
    const SCRIPT: &str = r#"
        const a = new Audio();
        a.preload = "metadata";
        a.onloadedmetadata = () => { a.currentTime = 1.5; };
        a.onseeked = () => {
            document.title = "loaded " + a.duration.toFixed(1) + ", at " + a.currentTime.toFixed(1);
        };
        a.onerror = () => { document.title = "error " + (a.error ? a.error.code : "?"); };
        a.src = SRC;
    "#;

    /// The Linux app's content-security policy.
    fn app_csp() -> String {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.linux.conf.json")).unwrap();
        conf["app"]["security"]["csp"].as_str().unwrap().to_string()
    }

    /// What the built app's page reports when its `<audio>` is given `src`:
    /// a page on the `tauri` scheme, under the app's CSP.
    fn built_app_outcome(src: &str) -> String {
        let (window, view) = built_app_page(SCRIPT, src);
        let outcome = title_of(&view);
        window.close();
        outcome
    }

    /// The built app's page running `script` with `src` for its `SRC`.
    fn built_app_page(script: &str, src: &str) -> (gtk::Window, webkit2gtk::WebView) {
        let html = format!(
            r#"<meta http-equiv="Content-Security-Policy" content="{}"><script src="/t.js"></script>"#,
            app_csp()
        );
        let script = script.replace("SRC", &serde_json::to_string(src).unwrap());
        let context = webkit2gtk::WebContext::new_ephemeral();
        context.register_uri_scheme("tauri", move |request| {
            let (body, mime) = match request.path().as_deref() {
                Some("/t.js") => (script.clone(), "text/javascript"),
                _ => (html.clone(), "text/html"),
            };
            let bytes = gtk::glib::Bytes::from_owned(body.into_bytes());
            let stream = gtk::gio::MemoryInputStream::from_bytes(&bytes);
            request.finish(&stream, bytes.len() as i64, Some(mime));
        });
        // as wry registers the app's scheme
        context
            .security_manager()
            .unwrap()
            .register_uri_scheme_as_secure("tauri");
        bypass_proxy(&context);
        let view = webkit2gtk::WebView::with_context(&context);
        let window = gtk::Window::new(gtk::WindowType::Toplevel);
        window.add(&view);
        window.show_all();
        view.load_uri("tauri://localhost/");
        (window, view)
    }

    /// What the page reports in its title.
    fn title_of(view: &webkit2gtk::WebView) -> String {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            gtk::main_iteration_do(false);
            match view.title() {
                Some(t) if !t.is_empty() => break t.to_string(),
                _ if Instant::now() > deadline => break "nothing in 20 s".to_string(),
                _ => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    }

    /// The page plays what `SRC` evaluates to, pauses and reports.
    const PAUSING: &str = r#"
        const a = new Audio();
        a.muted = true;
        a.ontimeupdate = () => {
            if (a.currentTime > 0.2 && !a.paused) { a.pause(); document.title = "paused"; }
        };
        a.onerror = () => { document.title = "error " + (a.error ? a.error.code : "?"); };
        a.src = SRC;
        a.play().catch((e) => { document.title = "no play: " + e; });
    "#;

    /// Twenty minutes of silence (16 kHz, 16 bits, one channel) that take
    /// no room on the disk: more than the webview takes in one request.
    fn long_recording(path: &Path) {
        let data: u32 = 1200 * 32000;
        let mut head = Vec::new();
        head.extend_from_slice(b"RIFF");
        head.extend_from_slice(&(36 + data).to_le_bytes());
        head.extend_from_slice(b"WAVEfmt ");
        head.extend_from_slice(&16u32.to_le_bytes());
        for n in [1u16, 1] {
            head.extend_from_slice(&n.to_le_bytes());
        }
        for n in [16000u32, 32000] {
            head.extend_from_slice(&n.to_le_bytes());
        }
        for n in [2u16, 16] {
            head.extend_from_slice(&n.to_le_bytes());
        }
        head.extend_from_slice(b"data");
        head.extend_from_slice(&data.to_le_bytes());
        let mut file = std::fs::File::create(path).unwrap();
        file.write_all(&head).unwrap();
        file.set_len(44 + data as u64).unwrap();
    }

    /// A server on localhost with the page, as Vite's is under `tauri dev`.
    fn dev_server(script: String) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://localhost:{}/",
            listener.local_addr().unwrap().port()
        );
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut request = [0u8; 2048];
                let n = stream.read(&mut request).unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..n]).to_lowercase();
                let (body, mime) = if request.starts_with("get /t.js") {
                    (script.as_str(), "text/javascript")
                } else {
                    (
                        r#"<script type="module" src="/t.js"></script>"#,
                        "text/html",
                    )
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        url
    }

    /// What the page reports in a real Tauri app that has the server's
    /// plugin, as Lake has: the page finds the server by the global the
    /// plugin sets. Its window is the one in the config and its page the dev
    /// server's, as under `tauri dev`; a test build is a dev build.
    fn dev_app_outcome(server: &MediaServer, clip: &Path) -> String {
        use std::sync::atomic::{AtomicBool, Ordering};
        use tauri::Manager;
        // the path escaped as the UI's `mediaUrl` escapes it
        let src = format!(
            r#"window.{GLOBAL} + {}.split("/").map(encodeURIComponent).join("/")"#,
            serde_json::to_string(clip.to_str().unwrap()).unwrap()
        );
        let mut context = tauri::generate_context!();
        let config = context.config_mut();
        config.build.dev_url = Some(dev_server(SCRIPT.replace("SRC", &src)).parse().unwrap());
        // nothing of this app lands in the real Lake's folders
        config.identifier = "audio.droplet.lake.test".into();
        for window in &mut config.app.windows {
            window.incognito = true;
        }
        let app = tauri::Builder::default()
            .any_thread()
            .plugin(server.plugin())
            .setup(|app| {
                bypass_proxy_in(app);
                Ok(())
            })
            .build(context)
            .unwrap();

        // a watcher asks the running app for the page's title, then closes
        // its window, which ends the app
        let handle = app.handle().clone();
        let over = Arc::new(AtomicBool::new(false));
        let app_over = over.clone();
        let watcher = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(20);
            let (tx, rx) = std::sync::mpsc::channel();
            let outcome = loop {
                if app_over.load(Ordering::SeqCst) {
                    return "the app quit first".to_string();
                }
                if let Some(window) = handle.webview_windows().values().next() {
                    let tx = tx.clone();
                    let _ = window.with_webview(move |webview| {
                        let _ = tx.send(webview.inner().title());
                    });
                }
                match rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(Some(t)) if !t.is_empty() => break t.to_string(),
                    _ if Instant::now() > deadline => break "nothing in 20 s".to_string(),
                    _ => std::thread::sleep(Duration::from_millis(20)),
                }
            };
            for window in handle.webview_windows().values() {
                let _ = window.destroy();
            }
            outcome
        });
        app.run_return(|_, _| {});
        over.store(true, Ordering::SeqCst);
        watcher.join().unwrap()
    }

    /// The tracked recording, played as the app's pages play it. One test
    /// for all of it: GTK belongs to the thread that started it.
    #[test]
    fn a_recording_plays_in_the_linux_webview_and_no_other_file_does() {
        // software rendering, so a virtual display is enough
        std::env::set_var("WEBKIT_DISABLE_COMPOSITING_MODE", "1");
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
        // a proxy that is not there: the player must not ask it for the
        // server (the test's own page on localhost is let past it)
        std::env::set_var("http_proxy", "http://127.0.0.1:9");
        std::env::set_var("no_proxy", "localhost");
        gtk::init().expect("needs a display: xvfb-run -a cargo test --workspace");
        let recording = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/recording.wav"
        ))
        .unwrap();
        let f = fixture(&recording);

        let good = url(&f.server, &f.clip);
        assert_eq!(
            built_app_outcome(&good),
            "loaded 2.0, at 1.5",
            "the built app"
        );
        // a recording outside the library: not from the server, not from disk
        let outside = url(&f.server, &f.other);
        assert_eq!(built_app_outcome(&outside), "error 4", "outside");
        let on_disk = format!("file://{}", escaped(&f.clip));
        assert_eq!(built_app_outcome(&on_disk), "error 4", "a file URL");

        // a protected library's recording, which Lake holds in memory
        f.server
            .serve_memories(move |id| (id == "m1").then(|| Arc::new(recording.clone())));
        let held = format!("{}{MEMORY}m1", f.server.base);
        assert_eq!(built_app_outcome(&held), "loaded 2.0, at 1.5", "held");
        let not_held = format!("{}{MEMORY}m2", f.server.base);
        assert_eq!(built_app_outcome(&not_held), "error 4", "not held");

        // the server has no write timeout, so a paused player must hold no
        // place. It holds none because the webview takes a long recording
        // ahead of playing, in pieces, and hangs up after each: this does
        // not show a player that waits with a connection open
        let long = f.clip.with_file_name("long.wav");
        long_recording(&long);
        let (window, view) = built_app_page(PAUSING, &url(&f.server, &long));
        assert_eq!(title_of(&view), "paused");
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut free_since = None;
        loop {
            gtk::main_iteration_do(false);
            if f.server.busy.load(Ordering::SeqCst) > 0 {
                free_since = None;
            } else if free_since.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(2)
            {
                break;
            }
            assert!(Instant::now() < deadline, "a paused player holds a place");
            std::thread::sleep(Duration::from_millis(5));
        }
        window.close();

        assert_eq!(
            dev_app_outcome(&f.server, &f.clip),
            "loaded 2.0, at 1.5",
            "tauri dev"
        );
    }
}
