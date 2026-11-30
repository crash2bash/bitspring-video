//! Films on this computer, served to the person's television over the home network.
//!
//! The person names folders. A television running the player finds this computer by asking
//! the network who is there, asks to be let in, and from then on lists those folders and
//! reads the videos in them, as a file is read: any part of it, in any order.
//!
//! What this is careful about, since it listens on the network:
//!
//! - Nothing is served until the person has let that television in. The television shows a
//!   short code; the computer shows the television's name and the code it claims, and the
//!   person says yes or no. A yes gives the television a key of its own, kept on both sides.
//! - Only the folders named are served, only videos and the subtitle and sound files that go
//!   with them, and nothing is ever written. A path is followed to where it really leads
//!   before anything is read, so no link in a folder leads out of it.
//! - Only computers of a private network are answered at all.
//!
//! What it does not do: the network's own traffic is not encrypted, so someone already on
//! the same Wi-Fi who can listen to it can see what is watched, and the key. It is a
//! household's network that is trusted here, not the internet.

use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::queue;
use crate::sidecars;

/// The port televisions ask on, by a broadcast to the network, for who is serving films.
pub const ASK_PORT: u16 = 47810;
/// What they ask, and nothing else is answered.
pub const QUESTION: &[u8] = b"BitSpring Video?";
/// The port films are served on, when it is free; any other when it is not.
const SERVE_PORT: u16 = 47800;
/// The most televisions reading at once: each has a thread.
const MOST_CONNECTIONS: usize = 24;
/// The longest a request may be, and the longest a television may take to send one.
const LONGEST_REQUEST: usize = 8192;
const REQUEST_TIME: Duration = Duration::from_secs(10);
/// How long a television's request to be let in stands, and how many may be made in ten minutes.
const ASKING_STANDS: Duration = Duration::from_secs(120);
const MOST_ASKINGS: usize = 6;

/// What is asked of whoever starts the server: a television wants in. Given its name and the
/// code it shows; answers whether the person lets it in. Called on a thread of the server's
/// own, and may take as long as the person does.
pub type Approve = Box<dyn Fn(&str, &str) -> bool + Send + Sync>;

/// A television that has been let in.
#[derive(Clone, Serialize, Deserialize)]
struct Television {
    name: String,
    key: String,
}

/// What is kept between runs: who this computer says it is, and who has been let in.
#[derive(Default, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    id: String,
    #[serde(default)]
    televisions: Vec<Television>,
}

/// One of the folders served, by the name it is listed under.
struct Root {
    name: String,
    /// Where it really is, every link followed.
    path: PathBuf,
}

enum Asking {
    Waiting,
    Allowed(String),
    Refused,
}

/// The television now asking to be let in: one at a time.
struct Request {
    /// A number of the television's own making, by which it asks again how things stand.
    nonce: String,
    state: Asking,
    since: Instant,
}

struct State {
    name: String,
    roots: Vec<Root>,
    store: PathBuf,
    kept: Mutex<Kept>,
    request: Mutex<Option<Request>>,
    askings: Mutex<VecDeque<Instant>>,
    approve: Approve,
    connections: AtomicUsize,
    stop: AtomicBool,
    port: u16,
}

/// The server, running until it is dropped.
pub struct Share {
    state: Arc<State>,
    threads: Vec<thread::JoinHandle<()>>,
}

/// Bytes nobody can guess, from the system.
fn random(bytes: &mut [u8]) -> io::Result<()> {
    #[cfg(unix)]
    {
        std::fs::File::open("/dev/urandom")?.read_exact(bytes)
    }
    #[cfg(windows)]
    {
        #[link(name = "advapi32")]
        unsafe extern "system" {
            // RtlGenRandom, under the name it is exported by.
            fn SystemFunction036(buffer: *mut u8, length: u32) -> u8;
        }
        // SAFETY: the buffer is ours and as long as it is said to be.
        let ok = unsafe { SystemFunction036(bytes.as_mut_ptr(), bytes.len() as u32) };
        if ok == 0 {
            return Err(io::Error::other("the system gave no random bytes"));
        }
        Ok(())
    }
}

fn random_hex(bytes: usize) -> io::Result<String> {
    let mut raw = vec![0u8; bytes];
    random(&mut raw)?;
    Ok(raw.iter().map(|b| format!("{b:02x}")).collect())
}

/// Whether two keys are the same, taking as long whichever byte differs.
fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |all, (x, y)| all | (x ^ y)) == 0
}

/// Whether an address belongs to a private network: the only ones answered.
fn at_home(address: &IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => v4.is_private() || v4.is_link_local() || v4.is_loopback(),
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6
                    .to_ipv4_mapped()
                    .is_some_and(|v4| at_home(&IpAddr::V4(v4)))
        }
    }
}

/// What may be read from a served folder: videos, and the subtitle and sound files that go
/// with them. Anything else in the folder stays where it is.
fn served_kind(path: &Path) -> bool {
    let text = path.to_string_lossy();
    queue::is_video(path) || sidecars::is_subtitle_file(&text) || sidecars::is_sound_file(&text)
}

impl Share {
    /// Start serving `folders` as the computer `name`. `store` is the file approved
    /// televisions are kept in. Folders that cannot be found are left out; with none left
    /// there is nothing to serve.
    pub fn start(
        name: &str,
        folders: &[PathBuf],
        store: &Path,
        approve: Approve,
    ) -> io::Result<Share> {
        let mut roots: Vec<Root> = Vec::new();
        for folder in folders {
            let Ok(path) = folder.canonicalize() else {
                continue;
            };
            if !path.is_dir() {
                continue;
            }
            let mut listed = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            // Two folders of one name are told apart by a number.
            let taken = roots
                .iter()
                .filter(|r| r.name == listed || r.name.starts_with(&format!("{listed} (")))
                .count();
            if taken > 0 {
                listed = format!("{listed} ({})", taken + 1);
            }
            roots.push(Root { name: listed, path });
        }
        if roots.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "none of the folders to share exists",
            ));
        }
        let mut kept: Kept = std::fs::read_to_string(store)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        if kept.id.len() != 16 {
            kept.id = random_hex(8)?;
        }
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, SERVE_PORT))
            .or_else(|_| TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)))?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let state = Arc::new(State {
            name: name.chars().filter(|c| !c.is_control()).take(64).collect(),
            roots,
            store: store.to_path_buf(),
            kept: Mutex::new(kept),
            request: Mutex::new(None),
            askings: Mutex::new(VecDeque::new()),
            approve,
            connections: AtomicUsize::new(0),
            stop: AtomicBool::new(false),
            port,
        });
        state.save();

        let mut threads = Vec::new();
        let serving = state.clone();
        threads.push(
            thread::Builder::new()
                .name("bsv-share".into())
                .spawn(move || accept(listener, serving))?,
        );
        // Being found is a convenience: without it a television can still be told the address.
        if let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, ASK_PORT)) {
            let answering = state.clone();
            threads.push(
                thread::Builder::new()
                    .name("bsv-share-found".into())
                    .spawn(move || answer(socket, answering))?,
            );
        }
        Ok(Share { state, threads })
    }

    /// The port films are served on.
    pub fn port(&self) -> u16 {
        self.state.port
    }

    /// The folders served, by the names they are listed under.
    pub fn folders(&self) -> Vec<(String, PathBuf)> {
        self.state
            .roots
            .iter()
            .map(|r| (r.name.clone(), r.path.clone()))
            .collect()
    }

    /// The televisions that have been let in, by name.
    pub fn televisions(&self) -> Vec<String> {
        self.state
            .kept
            .lock()
            .unwrap()
            .televisions
            .iter()
            .map(|t| t.name.clone())
            .collect()
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::Release);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

impl State {
    fn save(&self) {
        let kept = self.kept.lock().unwrap();
        if let Ok(text) = serde_json::to_string_pretty(&*kept) {
            if let Some(folder) = self.store.parent() {
                let _ = std::fs::create_dir_all(folder);
            }
            // The keys in it are what lets a television in: for this person's eyes only.
            let _ = std::fs::write(&self.store, text);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ =
                    std::fs::set_permissions(&self.store, std::fs::Permissions::from_mode(0o600));
            }
        }
    }

    fn knows(&self, key: &str) -> bool {
        let kept = self.kept.lock().unwrap();
        // Every key is looked at, so that how long it takes says nothing of which matched.
        kept.televisions
            .iter()
            .fold(false, |found, t| same(&t.key, key) | found)
    }

    /// A television asks to be let in, or asks again how its asking stands.
    fn ask(self: &Arc<Self>, nonce: &str, name: &str, code: &str) -> String {
        let mut request = self.request.lock().unwrap();
        if let Some(current) = request.as_ref() {
            if current.nonce == nonce {
                return match &current.state {
                    Asking::Waiting if current.since.elapsed() < ASKING_STANDS => {
                        r#"{"state":"waiting"}"#.to_string()
                    }
                    Asking::Waiting | Asking::Refused => r#"{"state":"refused"}"#.to_string(),
                    Asking::Allowed(key) => format!(r#"{{"state":"allowed","key":"{key}"}}"#),
                };
            }
            if matches!(current.state, Asking::Waiting) && current.since.elapsed() < ASKING_STANDS {
                return r#"{"state":"busy"}"#.to_string();
            }
        }
        // Not asked over and over: a code is four figures, and a person would tire of it.
        let mut askings = self.askings.lock().unwrap();
        while askings
            .front()
            .is_some_and(|at| at.elapsed() > Duration::from_secs(600))
        {
            askings.pop_front();
        }
        if askings.len() >= MOST_ASKINGS {
            return r#"{"state":"later"}"#.to_string();
        }
        askings.push_back(Instant::now());
        drop(askings);

        *request = Some(Request {
            nonce: nonce.to_string(),
            state: Asking::Waiting,
            since: Instant::now(),
        });
        let (state, nonce, name, code) = (
            self.clone(),
            nonce.to_string(),
            name.to_string(),
            code.to_string(),
        );
        let _ = thread::Builder::new()
            .name("bsv-share-ask".into())
            .spawn(move || {
                let allowed = (state.approve)(&name, &code);
                let key = if allowed { random_hex(16).ok() } else { None };
                if let Some(key) = &key {
                    let mut kept = state.kept.lock().unwrap();
                    kept.televisions.push(Television {
                        name: name.clone(),
                        key: key.clone(),
                    });
                    drop(kept);
                    state.save();
                }
                let mut request = state.request.lock().unwrap();
                if let Some(current) = request.as_mut().filter(|r| r.nonce == nonce) {
                    current.state = match key {
                        Some(key) => Asking::Allowed(key),
                        None => Asking::Refused,
                    };
                    current.since = Instant::now();
                }
            });
        r#"{"state":"waiting"}"#.to_string()
    }

    /// Where a path of the address leads on this computer: inside the root it names, every
    /// link followed, or nowhere.
    fn resolve(&self, parts: &[String]) -> Option<(usize, PathBuf)> {
        let (root, rest) = parts.split_first()?;
        let index: usize = root.parse().ok()?;
        let root = self.roots.get(index)?;
        let mut path = root.path.clone();
        for part in rest {
            path.push(part);
        }
        let real = path.canonicalize().ok()?;
        real.starts_with(&root.path).then_some((index, real))
    }
}

/// Answer televisions asking who is there.
fn answer(socket: UdpSocket, state: Arc<State>) {
    let _ = socket.set_read_timeout(Some(Duration::from_millis(500)));
    let mut buffer = [0u8; 64];
    while !state.stop.load(Ordering::Acquire) {
        let Ok((length, from)) = socket.recv_from(&mut buffer) else {
            continue;
        };
        if &buffer[..length] != QUESTION || !at_home(&from.ip()) {
            continue;
        }
        let id = state.kept.lock().unwrap().id.clone();
        let reply = serde_json::json!({ "name": state.name, "id": id, "port": state.port });
        let _ = socket.send_to(reply.to_string().as_bytes(), from);
    }
}

fn accept(listener: TcpListener, state: Arc<State>) {
    while !state.stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, from)) => {
                if !at_home(&from.ip())
                    || state.connections.load(Ordering::Acquire) >= MOST_CONNECTIONS
                {
                    continue; // dropped: closed without a word
                }
                state.connections.fetch_add(1, Ordering::AcqRel);
                let serving = state.clone();
                let spawned =
                    thread::Builder::new()
                        .name("bsv-share-read".into())
                        .spawn(move || {
                            let _ = serve(stream, &serving);
                            serving.connections.fetch_sub(1, Ordering::AcqRel);
                        });
                if spawned.is_err() {
                    state.connections.fetch_sub(1, Ordering::AcqRel);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(50))
            }
            Err(_) => thread::sleep(Duration::from_millis(200)),
        }
    }
}

/// "%20" back to a space, strictly: text that is not UTF-8 afterwards is no path of ours.
fn decode(part: &str) -> Option<String> {
    let bytes = part.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let high = (*bytes.get(at + 1)? as char).to_digit(16)?;
            let low = (*bytes.get(at + 2)? as char).to_digit(16)?;
            out.push((high * 16 + low) as u8);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A path of an address as its parts, each a plain name: none empty, none `.` or `..`, none
/// hidden, none holding a separator or a control character once decoded.
fn parts_of(path: &str) -> Option<Vec<String>> {
    let mut parts = Vec::new();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        let name = decode(part)?;
        let plain = !name.is_empty()
            && !name.starts_with('.')
            && !name.contains(['/', '\\'])
            && !name.chars().any(|c| c.is_control());
        if !plain {
            return None;
        }
        parts.push(name);
    }
    Some(parts)
}

/// A name written so that it can stand in an address.
pub fn encode(name: &str) -> String {
    let mut out = String::new();
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn query<'a>(query: &'a str, name: &str) -> Option<&'a str> {
    query
        .split('&')
        .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
}

fn respond(
    stream: &mut TcpStream,
    status: &str,
    kind: &str,
    body: &[u8],
    head: bool,
) -> io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    if !head {
        stream.write_all(body)?;
    }
    stream.flush()
}

fn not_found(stream: &mut TcpStream) -> io::Result<()> {
    respond(stream, "404 Not Found", "text/plain", b"", false)
}

/// Read one request and answer it.
fn serve(mut stream: TcpStream, state: &Arc<State>) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(REQUEST_TIME))?;
    stream.set_write_timeout(Some(Duration::from_secs(30)))?;
    let mut reader = BufReader::new(stream.try_clone()?.take(LONGEST_REQUEST as u64));
    let mut first = String::new();
    reader.read_line(&mut first)?;
    let mut range = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(()); // cut off, or longer than a request is allowed to be
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("range")
        {
            range = Some(value.trim().to_string());
        }
    }
    let mut words = first.split_whitespace();
    let (Some(method), Some(target)) = (words.next(), words.next()) else {
        return Ok(());
    };
    let head = method == "HEAD";
    if method != "GET" && !head {
        return respond(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain",
            b"",
            false,
        );
    }
    let (path, asked) = target.split_once('?').unwrap_or((target, ""));
    let Some(parts) = parts_of(path) else {
        return not_found(&mut stream);
    };
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();

    match parts.as_slice() {
        // Who is here: asked by anyone at home, before being let in.
        ["hello"] => {
            let id = state.kept.lock().unwrap().id.clone();
            let body = serde_json::json!({ "name": state.name, "id": id, "version": 1 });
            respond(
                &mut stream,
                "200 OK",
                "application/json",
                body.to_string().as_bytes(),
                head,
            )
        }
        ["pair"] => {
            let plain = |text: &str, most: usize| {
                !text.is_empty()
                    && text.len() <= most
                    && text.bytes().all(|b| b.is_ascii_alphanumeric())
            };
            let nonce = query(asked, "i").unwrap_or_default();
            let code = query(asked, "c").unwrap_or_default();
            let name: String = decode(query(asked, "n").unwrap_or_default())
                .unwrap_or_default()
                .chars()
                .filter(|c| !c.is_control())
                .take(48)
                .collect();
            let fits = plain(nonce, 64)
                && nonce.len() >= 16
                && plain(code, 6)
                && code.len() >= 4
                && code.bytes().all(|b| b.is_ascii_digit());
            if !fits || name.trim().is_empty() {
                return not_found(&mut stream);
            }
            let body = state.ask(nonce, name.trim(), code);
            respond(
                &mut stream,
                "200 OK",
                "application/json",
                body.as_bytes(),
                head,
            )
        }
        // Everything else is for a television that has been let in, by its key.
        [key, rest @ ..] if state.knows(key) => {
            let rest: Vec<String> = rest.iter().map(|part| part.to_string()).collect();
            match rest.split_first() {
                Some((what, parts)) if what == "list" => list(&mut stream, state, parts, head),
                Some((what, parts)) if what == "file" => {
                    file(&mut stream, state, parts, range.as_deref(), head)
                }
                _ => not_found(&mut stream),
            }
        }
        _ => not_found(&mut stream),
    }
}

/// What a folder holds: its folders, and its videos by size. Without a path: the folders served.
fn list(stream: &mut TcpStream, state: &State, parts: &[String], head: bool) -> io::Result<()> {
    #[derive(Serialize)]
    struct Entry {
        name: String,
        /// The path to ask for it by, each part written for an address.
        path: String,
        folder: bool,
        size: u64,
    }
    let mut entries = Vec::new();
    let name;
    if parts.is_empty() {
        name = state.name.clone();
        for (index, root) in state.roots.iter().enumerate() {
            entries.push(Entry {
                name: root.name.clone(),
                path: index.to_string(),
                folder: true,
                size: 0,
            });
        }
    } else {
        let Some((index, folder)) = state.resolve(parts) else {
            return not_found(stream);
        };
        let Ok(read) = std::fs::read_dir(&folder) else {
            return not_found(stream);
        };
        name = if parts.len() == 1 {
            state.roots[index].name.clone()
        } else {
            parts.last().cloned().unwrap_or_default()
        };
        let here: String = parts
            .iter()
            .map(|part| encode(part))
            .collect::<Vec<_>>()
            .join("/");
        for entry in read.flatten() {
            let file = entry.file_name().to_string_lossy().into_owned();
            if file.starts_with('.') {
                continue;
            }
            // What the name leads to, not what it is: a link to a folder is a folder.
            let Ok(about) = std::fs::metadata(entry.path()) else {
                continue;
            };
            if about.is_dir() || (about.is_file() && queue::is_video(Path::new(&file))) {
                entries.push(Entry {
                    path: format!("{here}/{}", encode(&file)),
                    name: file,
                    folder: about.is_dir(),
                    size: if about.is_file() { about.len() } else { 0 },
                });
            }
        }
        entries.sort_by(|a, b| {
            b.folder
                .cmp(&a.folder)
                .then_with(|| queue::natural(&a.name, &b.name))
        });
        entries.truncate(5000);
    }
    let body = serde_json::json!({ "name": name, "entries": entries });
    respond(
        stream,
        "200 OK",
        "application/json",
        body.to_string().as_bytes(),
        head,
    )
}

/// The part of a file a `Range` header asks for, as (first byte, how many); `None` when it
/// asks for nothing a file of `size` has.
fn asked_range(range: Option<&str>, size: u64) -> Option<(u64, u64)> {
    let Some(range) = range else {
        return Some((0, size));
    };
    let spec = range.strip_prefix("bytes=")?;
    // One stretch only: a player never asks for several.
    let (first, last) = spec.split_once('-')?;
    if first.is_empty() {
        // The last so many bytes.
        let count: u64 = last.parse().ok()?;
        let count = count.min(size);
        return (count > 0).then_some((size - count, count));
    }
    let first: u64 = first.parse().ok()?;
    if first >= size {
        return None;
    }
    let last = match last {
        "" => size - 1,
        text => text.parse::<u64>().ok()?.min(size - 1),
    };
    (last >= first).then(|| (first, last - first + 1))
}

/// A file of a served folder, whole or the part asked for.
fn file(
    stream: &mut TcpStream,
    state: &State,
    parts: &[String],
    range: Option<&str>,
    head: bool,
) -> io::Result<()> {
    let Some((_, path)) = state.resolve(parts) else {
        return not_found(stream);
    };
    if !served_kind(&path) {
        return not_found(stream);
    }
    let Ok(mut file) = std::fs::File::open(&path) else {
        return not_found(stream);
    };
    let about = file.metadata()?;
    if !about.is_file() {
        return not_found(stream);
    }
    let size = about.len();
    let Some((first, count)) = asked_range(range, size) else {
        write!(
            stream,
            "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{size}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )?;
        return stream.flush();
    };
    let partial = range.is_some();
    write!(
        stream,
        "HTTP/1.1 {}\r\nContent-Type: application/octet-stream\r\nAccept-Ranges: bytes\r\nContent-Length: {count}\r\n",
        if partial {
            "206 Partial Content"
        } else {
            "200 OK"
        }
    )?;
    if partial {
        write!(
            stream,
            "Content-Range: bytes {first}-{}/{size}\r\n",
            first + count - 1
        )?;
    }
    write!(
        stream,
        "Cache-Control: no-store\r\nConnection: close\r\n\r\n"
    )?;
    if head {
        return stream.flush();
    }
    file.seek(SeekFrom::Start(first))?;
    let mut left = count;
    let mut buffer = vec![0u8; 256 * 1024];
    while left > 0 && !state.stop.load(Ordering::Acquire) {
        let want = buffer.len().min(left as usize);
        let got = file.read(&mut buffer[..want])?;
        if got == 0 {
            break;
        }
        stream.write_all(&buffer[..got])?;
        left -= got as u64;
    }
    stream.flush()
}

/// The addresses of this computer on its networks, for telling a person where it is served.
pub fn addresses() -> Vec<Ipv4Addr> {
    // The system says which of its addresses it would speak from, without anything being sent.
    let mut found = Vec::new();
    for towards in ["192.168.0.1:9", "10.0.0.1:9", "172.16.0.1:9"] {
        if let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
            && socket.connect(towards).is_ok()
            && let Ok(SocketAddr::V4(local)) = socket.local_addr()
            && at_home(&IpAddr::V4(*local.ip()))
            && !local.ip().is_loopback()
            && !found.contains(local.ip())
        {
            found.push(*local.ip());
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_plain_names_or_nothing() {
        assert_eq!(
            parts_of("/0/Films/One%20Two.mkv"),
            Some(vec!["0".into(), "Films".into(), "One Two.mkv".into()])
        );
        assert_eq!(parts_of("//0///a/"), Some(vec!["0".into(), "a".into()]));
        for path in [
            "/0/../secret",
            "/0/%2E%2E/secret",
            "/0/..%2Fsecret",
            "/0/a%2Fb",
            "/0/a%5Cb",
            "/0/.hidden",
            "/0/%2Ehidden",
            "/0/a%00b",
            "/0/a%0Ab",
            "/0/%ZZ",
            "/0/%FF",
            "/0/a%2",
        ] {
            assert_eq!(parts_of(path), None, "{path}");
        }
    }

    #[test]
    fn a_name_survives_being_written_into_an_address() {
        for name in [
            "One Two.mkv",
            "Фильм [1080p] (2020).mkv",
            "a%20b&c=d?e#f",
            "100%",
        ] {
            assert_eq!(decode(&encode(name)).as_deref(), Some(name));
            assert!(!encode(name).contains(['/', ' ', '?', '#', '&']));
        }
    }

    #[test]
    fn a_range_is_the_part_asked_for() {
        assert_eq!(asked_range(None, 100), Some((0, 100)));
        assert_eq!(asked_range(Some("bytes=0-"), 100), Some((0, 100)));
        assert_eq!(asked_range(Some("bytes=10-19"), 100), Some((10, 10)));
        assert_eq!(asked_range(Some("bytes=90-500"), 100), Some((90, 10)));
        assert_eq!(asked_range(Some("bytes=-10"), 100), Some((90, 10)));
        assert_eq!(asked_range(Some("bytes=-500"), 100), Some((0, 100)));
        for range in [
            "bytes=100-",
            "bytes=20-10",
            "bytes=a-b",
            "bytes=",
            "lines=1-2",
            "bytes=-0",
            "bytes=1-2,5-6x",
        ] {
            assert_eq!(asked_range(Some(range), 100), None, "{range}");
        }
    }

    #[test]
    fn keys_are_compared_whole() {
        assert!(same("abcdef", "abcdef"));
        assert!(!same("abcdef", "abcdeg"));
        assert!(!same("abcdef", "abcde"));
        assert!(!same("", "a"));
    }

    /// A folder with a film in it, a file that is no film, and a link that leads out.
    fn shelf() -> (PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!(
            "bsv-share-test-{}-{}",
            std::process::id(),
            random_hex(4).unwrap()
        ));
        let shared = base.join("Films");
        std::fs::create_dir_all(shared.join("Series")).unwrap();
        std::fs::write(shared.join("One.mkv"), b"0123456789").unwrap();
        std::fs::write(shared.join("Series").join("Episode 2.mkv"), b"two").unwrap();
        std::fs::write(shared.join("Series").join("Episode 10.mkv"), b"ten").unwrap();
        std::fs::write(shared.join("notes.txt"), b"private").unwrap();
        std::fs::write(base.join("outside.mkv"), b"outside").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(base.join("outside.mkv"), shared.join("link.mkv")).unwrap();
        (base, shared)
    }

    fn get(port: u16, target: &str, range: Option<&str>) -> (String, Vec<u8>) {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        let range = range.map(|r| format!("Range: {r}\r\n")).unwrap_or_default();
        write!(stream, "GET {target} HTTP/1.1\r\nHost: x\r\n{range}\r\n").unwrap();
        let mut all = Vec::new();
        stream.read_to_end(&mut all).unwrap();
        let split = all
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .map_or(all.len(), |at| at + 4);
        let head = String::from_utf8_lossy(&all[..split]).into_owned();
        (
            head.lines().next().unwrap_or_default().to_string(),
            all[split..].to_vec(),
        )
    }

    #[test]
    fn a_television_is_let_in_and_reads_only_what_is_shared() {
        let (base, shared) = shelf();
        let store = base.join("shared.json");
        let share = Share::start(
            "Test Mac",
            &[shared],
            &store,
            Box::new(|name, code| name == "Living room" && code == "4821"),
        )
        .unwrap();
        let port = share.port();

        // Before it is let in: who is here, and nothing else.
        let (status, body) = get(port, "/hello", None);
        assert!(status.contains("200"), "{status}");
        assert!(String::from_utf8_lossy(&body).contains("Test Mac"));
        let nobody = "0".repeat(32);
        assert!(
            get(port, &format!("/{nobody}/list"), None)
                .0
                .contains("404")
        );
        assert!(
            get(port, &format!("/{nobody}/file/0/One.mkv"), None)
                .0
                .contains("404")
        );

        // A television that the person refuses gets nothing.
        let (_, body) = get(port, "/pair?i=aaaaaaaaaaaaaaaa&n=Stranger&c=1111", None);
        assert!(String::from_utf8_lossy(&body).contains("waiting"));
        let mut state = String::new();
        for _ in 0..100 {
            state = String::from_utf8_lossy(
                &get(port, "/pair?i=aaaaaaaaaaaaaaaa&n=Stranger&c=1111", None).1,
            )
            .into_owned();
            if !state.contains("waiting") {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(state.contains("refused"), "{state}");

        // One the person lets in is given a key.
        get(
            port,
            "/pair?i=bbbbbbbbbbbbbbbb&n=Living%20room&c=4821",
            None,
        );
        let mut key = String::new();
        for _ in 0..100 {
            let state = String::from_utf8_lossy(
                &get(
                    port,
                    "/pair?i=bbbbbbbbbbbbbbbb&n=Living%20room&c=4821",
                    None,
                )
                .1,
            )
            .into_owned();
            if let Some(at) = state.find(r#""key":""#) {
                key = state[at + 7..at + 7 + 32].to_string();
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(key.len(), 32, "no key was given");
        assert_eq!(share.televisions(), vec!["Living room".to_string()]);

        // With it: the folders, a folder's videos in the order of their names, and a film.
        let roots =
            String::from_utf8_lossy(&get(port, &format!("/{key}/list"), None).1).into_owned();
        assert!(roots.contains(r#""name":"Films""#), "{roots}");
        let films =
            String::from_utf8_lossy(&get(port, &format!("/{key}/list/0"), None).1).into_owned();
        assert!(
            films.contains("One.mkv") && films.contains("Series"),
            "{films}"
        );
        assert!(
            !films.contains("notes.txt"),
            "what is no video is not listed: {films}"
        );
        let series = String::from_utf8_lossy(&get(port, &format!("/{key}/list/0/Series"), None).1)
            .into_owned();
        assert!(
            series.find("Episode 2").unwrap() < series.find("Episode 10").unwrap(),
            "{series}"
        );

        let (status, body) = get(port, &format!("/{key}/file/0/One.mkv"), None);
        assert!(status.contains("200"), "{status}");
        assert_eq!(body, b"0123456789");
        let (status, body) = get(port, &format!("/{key}/file/0/One.mkv"), Some("bytes=3-5"));
        assert!(status.contains("206"), "{status}");
        assert_eq!(body, b"345");
        assert!(
            get(port, &format!("/{key}/file/0/One.mkv"), Some("bytes=50-"))
                .0
                .contains("416")
        );

        // And nothing else: not what is no film, not what lies outside, by any spelling.
        for target in [
            format!("/{key}/file/0/notes.txt"),
            format!("/{key}/file/0/../outside.mkv"),
            format!("/{key}/file/0/%2E%2E/outside.mkv"),
            format!("/{key}/file/0/..%2Foutside.mkv"),
            format!("/{key}/file/1/One.mkv"),
            format!("/{key}/file/0/link.mkv"),
            format!("/{key}/list/0/.."),
            format!("/{key}/file/0/Series"),
        ] {
            let (status, body) = get(port, &target, None);
            assert!(status.contains("404"), "{target}: {status}");
            assert!(body.is_empty(), "{target}");
        }
        // Writing is not a thing it does.
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        write!(
            stream,
            "PUT /{key}/file/0/new.mkv HTTP/1.1\r\nContent-Length: 1\r\n\r\nx"
        )
        .unwrap();
        let mut answer = String::new();
        let _ = stream.read_to_string(&mut answer);
        assert!(answer.contains("405"), "{answer}");

        // The key is kept for the next run, where only this person reads it.
        drop(share);
        let kept = std::fs::read_to_string(&store).unwrap();
        assert!(kept.contains(&key));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&store).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let _ = std::fs::remove_dir_all(base);
    }
}
