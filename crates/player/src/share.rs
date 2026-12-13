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
//! - After that the key itself never travels. Anyone on the network can claim to be this
//!   computer (who it says it is can be heard by all), so a television first has the
//!   computer prove that it holds the key: it sends a number, and takes back a keyed sum of
//!   that number, a number of the computer's and the address it is speaking to, which only
//!   the holder of the key can make and which is of no use from another address. What it
//!   then asks by is a pass worked out from the same things on both sides, good for some
//!   hours and for that television's address only.
//! - Only the folders named are served, only videos and the subtitle and sound files that go
//!   with them, and nothing is ever written. A path is followed to where it really leads
//!   before anything is read, so no link in a folder leads out of it.
//! - Only computers of a private network are answered at all.
//!
//! What it does not do: the network's own traffic is not encrypted, so someone already on
//! the same Wi-Fi who can listen to it can see what is watched, and the key. It is a
//! household's network that is trusted here, not the internet.

use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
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
/// The most connections served at once (each has a thread), and the most to one address: a
/// player reading a film and looking through folders needs a handful.
const MOST_CONNECTIONS: usize = 24;
const MOST_FROM_ONE: usize = 8;
/// The longest a request may be, and the longest a television may take to send one.
const LONGEST_REQUEST: usize = 8192;
const REQUEST_TIME: Duration = Duration::from_secs(10);
/// How long a television's request to be let in stands, and how many may be made in ten minutes.
const ASKING_STANDS: Duration = Duration::from_secs(120);
const MOST_ASKINGS: usize = 6;
/// How long a pass is good for; how many are kept in all; and how many of one television at
/// one address, whose older ones go when it asks for more.
const PASS_LASTS: Duration = Duration::from_secs(12 * 3600);
const MOST_PASSES: usize = 64;
const MOST_PASSES_OF_ONE: usize = 2;
/// How long after a television read the last of a film it is still shown as watching.
const WATCHING_SHOWS: Duration = Duration::from_secs(20);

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
    /// What it is asked for by: made from where it is, so that it stays the same when
    /// folders are added and taken away around it, and from one run to the next. A film
    /// left unfinished is remembered by it.
    id: String,
    name: String,
    /// Where it really is, every link followed.
    path: PathBuf,
}

/// The folders to serve out of the ones named: those that exist, each once, in the order
/// given. Two of one name are told apart by a number.
fn roots_of(folders: &[PathBuf]) -> Vec<Root> {
    use sha2::{Digest, Sha256};
    let mut roots: Vec<Root> = Vec::new();
    for folder in folders {
        let Ok(path) = folder.canonicalize() else {
            continue;
        };
        if !path.is_dir() || roots.iter().any(|root| root.path == path) {
            continue;
        }
        let mut listed = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let taken = roots
            .iter()
            .filter(|r| r.name == listed || r.name.starts_with(&format!("{listed} (")))
            .count();
        if taken > 0 {
            listed = format!("{listed} ({})", taken + 1);
        }
        let sum = Sha256::digest(path.to_string_lossy().as_bytes());
        let id = sum[..6].iter().map(|b| format!("{b:02x}")).collect();
        roots.push(Root {
            id,
            name: listed,
            path,
        });
    }
    roots
}

/// A television that has been let in, as the person at the computer is shown it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Seen {
    /// What it is known by (see [`television_id`]): to forget it by.
    pub id: String,
    pub name: String,
    /// A film is being read by it, or was a moment ago.
    pub watching: bool,
}

/// When a television last read a film, and how many it is reading now.
#[derive(Default)]
struct Reading {
    now: usize,
    last: Option<Instant>,
}

/// A film being sent to a television: for as long as this is held, it counts as watching.
struct Sending<'a> {
    state: &'a State,
    who: String,
}

impl Drop for Sending<'_> {
    fn drop(&mut self) {
        let mut reading = self.state.reading.lock().unwrap();
        if let Some(of_this) = reading.get_mut(&self.who) {
            of_this.now = of_this.now.saturating_sub(1);
            of_this.last = Some(Instant::now());
        }
    }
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
    /// Where it asked from: nobody elsewhere is told how it stands.
    from: IpAddr,
    state: Asking,
    since: Instant,
}

/// What a television asks by once the computer has proved itself to it: worked out from the
/// key on both sides, never the key.
struct Pass {
    token: String,
    /// Which television's it is (see [`television_id`]).
    who: String,
    /// The address it was made for: it is no use from another.
    from: IpAddr,
    since: Instant,
    /// Something was asked by it. Only the holder of the key can work a pass out, so one
    /// that was used is a real television's, and is the last to make room for others.
    used: bool,
}

struct State {
    name: String,
    /// Changed while serving, when the person adds a folder or takes one away.
    roots: RwLock<Vec<Root>>,
    store: PathBuf,
    kept: Mutex<Kept>,
    request: Mutex<Option<Request>>,
    askings: Mutex<VecDeque<Instant>>,
    passes: Mutex<VecDeque<Pass>>,
    /// Which televisions are reading films, by what they are known by.
    reading: Mutex<HashMap<String, Reading>>,
    approve: Approve,
    /// Who is being served now, once for each connection.
    connections: Mutex<Vec<IpAddr>>,
    /// The folder frames of films are kept in, once made for a television's tiles.
    stills: PathBuf,
    /// Held while a film is looked at: one at a time, however many tiles ask at once.
    looking: Mutex<()>,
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

/// A sum of `text` that only a holder of `key` can make (HMAC-SHA-256), in hex.
pub fn keyed(key: &str, text: &str) -> String {
    use sha2::{Digest, Sha256};
    const BLOCK: usize = 64;
    let mut pad = [0u8; BLOCK];
    if key.len() > BLOCK {
        pad[..32].copy_from_slice(&Sha256::digest(key.as_bytes()));
    } else {
        pad[..key.len()].copy_from_slice(key.as_bytes());
    }
    let inner = Sha256::new()
        .chain_update(pad.map(|b| b ^ 0x36))
        .chain_update(text.as_bytes())
        .finalize();
    let outer = Sha256::new()
        .chain_update(pad.map(|b| b ^ 0x5c))
        .chain_update(inner)
        .finalize();
    outer.iter().map(|b| format!("{b:02x}")).collect()
}

/// What a television is known by without its key being said: a part of a sum made with it.
pub fn television_id(key: &str) -> String {
    keyed(key, "television")[..16].to_string()
}

/// What the computer proves itself with, and the pass both sides work out: sums over the
/// television's number, the computer's, and the address the television is speaking to.
pub fn proof(key: &str, theirs: &str, ours: &str, address: &str) -> String {
    keyed(key, &format!("computer\n{theirs}\n{ours}\n{address}"))
}

pub fn pass(key: &str, theirs: &str, ours: &str, address: &str) -> String {
    keyed(key, &format!("pass\n{theirs}\n{ours}\n{address}"))[..32].to_string()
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
    /// a television finds the computer and is shown that it shares nothing yet.
    pub fn start(
        name: &str,
        folders: &[PathBuf],
        store: &Path,
        approve: Approve,
    ) -> io::Result<Share> {
        let roots = roots_of(folders);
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
            roots: RwLock::new(roots),
            store: store.to_path_buf(),
            kept: Mutex::new(kept),
            request: Mutex::new(None),
            askings: Mutex::new(VecDeque::new()),
            passes: Mutex::new(VecDeque::new()),
            reading: Mutex::new(HashMap::new()),
            approve,
            connections: Mutex::new(Vec::new()),
            stills: store.with_file_name("shared-stills"),
            looking: Mutex::new(()),
            stop: AtomicBool::new(false),
            port,
        });
        state.save();
        forget_old_stills(&state.stills);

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
        let roots = self.state.roots.read().unwrap();
        roots
            .iter()
            .map(|r| (r.name.clone(), r.path.clone()))
            .collect()
    }

    /// Serve these folders from now on, in place of the ones served so far. A film being
    /// read goes on being read, if its folder is still among them.
    pub fn set_folders(&self, folders: &[PathBuf]) {
        *self.state.roots.write().unwrap() = roots_of(folders);
    }

    /// The televisions that have been let in.
    pub fn televisions(&self) -> Vec<Seen> {
        let kept = self.state.kept.lock().unwrap();
        let reading = self.state.reading.lock().unwrap();
        kept.televisions
            .iter()
            .map(|t| {
                let id = television_id(&t.key);
                let watching = reading.get(&id).is_some_and(|r| {
                    r.now > 0 || r.last.is_some_and(|at| at.elapsed() < WATCHING_SHOWS)
                });
                Seen {
                    id,
                    name: t.name.clone(),
                    watching,
                }
            })
            .collect()
    }

    /// A television read a film within `time`, or is reading one now: the computer had
    /// better stay awake.
    pub fn read_within(&self, time: Duration) -> bool {
        let reading = self.state.reading.lock().unwrap();
        reading
            .values()
            .any(|r| r.now > 0 || r.last.is_some_and(|at| at.elapsed() < time))
    }

    /// No longer let a television in: its key is thrown away and its passes with it, so
    /// what it is reading now is the last it reads. It may ask to be let in again.
    pub fn forget(&self, id: &str) {
        self.state
            .kept
            .lock()
            .unwrap()
            .televisions
            .retain(|t| television_id(&t.key) != id);
        self.state.save();
        self.state.passes.lock().unwrap().retain(|p| p.who != id);
        self.state.reading.lock().unwrap().remove(id);
    }

    /// What this computer is listed as on a television.
    pub fn name(&self) -> &str {
        &self.state.name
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

    /// Count a connection from `from` in, unless there are as many as are served.
    fn take_in(&self, from: IpAddr) -> bool {
        let mut connections = self.connections.lock().unwrap();
        let theirs = connections.iter().filter(|other| **other == from).count();
        if connections.len() >= MOST_CONNECTIONS || theirs >= MOST_FROM_ONE {
            return false;
        }
        connections.push(from);
        true
    }

    fn let_go(&self, from: IpAddr) {
        let mut connections = self.connections.lock().unwrap();
        if let Some(at) = connections.iter().position(|other| *other == from) {
            connections.swap_remove(at);
        }
    }

    /// Whose pass `token` is, if it is one in force for a television at `from`.
    fn admits(&self, token: &str, from: IpAddr) -> Option<String> {
        let mut passes = self.passes.lock().unwrap();
        passes.retain(|pass| pass.since.elapsed() < PASS_LASTS);
        // Every pass is looked at, so that how long it takes says nothing of which matched.
        passes.iter_mut().fold(None, |found, pass| {
            let this = same(&pass.token, token) & (pass.from == from);
            pass.used |= this;
            if this { Some(pass.who.clone()) } else { found }
        })
    }

    /// A film is about to be sent to the television known by `who`.
    fn sending(&self, who: String) -> Sending<'_> {
        let mut reading = self.reading.lock().unwrap();
        let of_this = reading.entry(who.clone()).or_default();
        of_this.now += 1;
        of_this.last = Some(Instant::now());
        Sending { state: self, who }
    }

    /// A television that was let in asks the computer to prove itself: `who` is what the
    /// television is known by, `theirs` a number of its making, `address` where it finds
    /// itself speaking to. The answer is a number of ours and the proof; and from now on
    /// that television, at `from`, is admitted by the pass that goes with them.
    ///
    /// What a television is known by is said aloud on the network, so anyone there can ask
    /// this in its name, though without the key they can neither check the answer nor work
    /// the pass out. Such asking must not cost a television its pass: asking again replaces
    /// only the older passes of the same television at the same address, and when there
    /// are too many in all, the ones nothing was ever asked by go first.
    fn prove(&self, who: &str, theirs: &str, address: &str, from: IpAddr) -> Option<String> {
        let (key, who) = {
            let kept = self.kept.lock().unwrap();
            kept.televisions
                .iter()
                .map(|t| (t.key.clone(), television_id(&t.key)))
                .find(|(_, id)| same(id, who))?
        };
        let ours = random_hex(16).ok()?;
        let mut passes = self.passes.lock().unwrap();
        passes.retain(|pass| pass.since.elapsed() < PASS_LASTS);
        let mut of_this_one = passes
            .iter()
            .filter(|pass| pass.from == from && pass.who == who)
            .count();
        // From the oldest on, until there is room for the new one.
        passes.retain(|pass| {
            let goes = of_this_one >= MOST_PASSES_OF_ONE && pass.from == from && pass.who == who;
            of_this_one -= usize::from(goes);
            !goes
        });
        while passes.len() >= MOST_PASSES {
            let at = passes.iter().position(|pass| !pass.used).unwrap_or(0);
            passes.remove(at);
        }
        passes.push_back(Pass {
            token: pass(&key, theirs, &ours, address),
            who,
            from,
            since: Instant::now(),
            used: false,
        });
        Some(format!(
            r#"{{"number":"{ours}","proof":"{}"}}"#,
            proof(&key, theirs, &ours, address)
        ))
    }

    /// A television asks to be let in, or asks again how its asking stands.
    fn ask(self: &Arc<Self>, nonce: &str, name: &str, code: &str, from: IpAddr) -> String {
        let mut request = self.request.lock().unwrap();
        if let Some(current) = request.as_ref() {
            if current.nonce == nonce && current.from == from {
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
            from,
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
    ///
    /// Also the name its root is listed under.
    fn resolve(&self, parts: &[String]) -> Option<(String, PathBuf)> {
        let (asked, rest) = parts.split_first()?;
        let roots = self.roots.read().unwrap();
        let root = roots.iter().find(|root| root.id == *asked)?;
        let mut path = root.path.clone();
        for part in rest {
            path.push(part);
        }
        let real = path.canonicalize().ok()?;
        real.starts_with(&root.path)
            .then(|| (root.name.clone(), real))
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
                let from = from.ip();
                // Dropped without a word: from outside the home, or more than is served at
                // once, in all or to one address.
                if !at_home(&from) || !state.take_in(from) {
                    continue;
                }
                let serving = state.clone();
                let spawned =
                    thread::Builder::new()
                        .name("bsv-share-read".into())
                        .spawn(move || {
                            let _ = serve(stream, &serving);
                            serving.let_go(from);
                        });
                if spawned.is_err() {
                    state.let_go(from);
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

/// A request's first line and headers, read within [`REQUEST_TIME`] from the first byte to
/// the last and no longer than [`LONGEST_REQUEST`]: one sent a byte at a time, to hold a
/// place, runs out of time like any other. `None` when it did not come whole.
fn read_request(stream: &mut TcpStream) -> io::Result<Option<String>> {
    let until = Instant::now() + REQUEST_TIME;
    let mut request = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        stream.set_read_timeout(Some(left))?;
        let got = match stream.read(&mut chunk) {
            Ok(0) => return Ok(None),
            Ok(got) => got,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        request.extend_from_slice(&chunk[..got]);
        if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
            request.truncate(end);
            return Ok(String::from_utf8(request).ok());
        }
        if request.len() > LONGEST_REQUEST {
            return Ok(None);
        }
    }
}

/// Read one request and answer it.
fn serve(mut stream: TcpStream, state: &Arc<State>) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_write_timeout(Some(Duration::from_secs(30)))?;
    // Who is asking, and at which of this computer's addresses they reached it.
    let from = stream.peer_addr()?.ip();
    let reached = stream.local_addr()?;
    let Some(request) = read_request(&mut stream)? else {
        return Ok(()); // cut off, too long, or too slow in coming
    };
    let mut lines = request.lines();
    let first = lines.next().unwrap_or_default();
    let mut range = None;
    for line in lines {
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
            let body = state.ask(nonce, name.trim(), code, from);
            respond(
                &mut stream,
                "200 OK",
                "application/json",
                body.as_bytes(),
                head,
            )
        }
        // A television that was let in has the computer prove itself, and is given what
        // goes into its pass.
        ["prove"] => {
            let hex = |text: &str, length: usize| {
                text.len() == length && text.bytes().all(|b| b.is_ascii_hexdigit())
            };
            let who = query(asked, "t").unwrap_or_default();
            let theirs = query(asked, "n").unwrap_or_default();
            if !hex(who, 16) || !hex(theirs, 32) {
                return not_found(&mut stream);
            }
            match state.prove(who, theirs, &reached.to_string(), from) {
                Some(body) => respond(
                    &mut stream,
                    "200 OK",
                    "application/json",
                    body.as_bytes(),
                    head,
                ),
                None => not_found(&mut stream),
            }
        }
        // Everything else is asked by a pass: this computer's name for itself, so that
        // what was watched can be told apart by computer, then the pass.
        [id, token, rest @ ..] if *id == state.kept.lock().unwrap().id.as_str() => {
            let Some(who) = state.admits(token, from) else {
                return not_found(&mut stream);
            };
            let rest: Vec<String> = rest.iter().map(|part| part.to_string()).collect();
            match rest.split_first() {
                Some((what, parts)) if what == "list" => list(&mut stream, state, parts, head),
                Some((what, parts)) if what == "file" => {
                    let _sending = state.sending(who);
                    file(&mut stream, state, parts, range.as_deref(), head)
                }
                // What a film is and what it looks like, for the television's tiles.
                Some((what, parts)) if what == "about" || what == "still" => {
                    glance(&mut stream, state, parts, asked, what == "still", head)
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
        for root in state.roots.read().unwrap().iter() {
            entries.push(Entry {
                name: root.name.clone(),
                path: root.id.clone(),
                folder: true,
                size: 0,
            });
        }
    } else {
        let Some((root, folder)) = state.resolve(parts) else {
            return not_found(stream);
        };
        let Ok(read) = std::fs::read_dir(&folder) else {
            return not_found(stream);
        };
        name = if parts.len() == 1 {
            root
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

/// How wide the frames made for a television's tiles are, in pixels.
const STILL_WIDTH: u32 = 960;
/// How long a frame is kept after it was made.
const STILLS_KEPT: Duration = Duration::from_secs(30 * 24 * 3600);

/// Frames made long ago are thrown away: the films may be gone, or changed.
fn forget_old_stills(folder: &Path) {
    let Ok(read) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in read.flatten() {
        let old = entry
            .metadata()
            .and_then(|about| about.modified())
            .ok()
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age > STILLS_KEPT);
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// A film's length and kind of picture (`about`, as JSON) or a frame of it (`still`, a PNG):
/// at the time `t` of the address in seconds, or where a frame is usually taken. A film is
/// opened once for both, and what was made is kept for the next asking.
fn glance(
    stream: &mut TcpStream,
    state: &State,
    parts: &[String],
    asked: &str,
    picture: bool,
    head: bool,
) -> io::Result<()> {
    use sha2::{Digest, Sha256};
    let Some((_, path)) = state.resolve(parts) else {
        return not_found(stream);
    };
    let Ok(about) = std::fs::metadata(&path) else {
        return not_found(stream);
    };
    if !about.is_file() || !queue::is_video(&path) {
        return not_found(stream);
    }
    // Whole seconds, within a day: what a film can be asked at, and few enough to keep.
    let at = query(asked, "t")
        .and_then(|t| t.parse::<f64>().ok())
        .filter(|t| t.is_finite() && (0.0..86400.0).contains(t))
        .map(f64::floor);
    let changed = about
        .modified()
        .ok()
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_secs());
    let sum = Sha256::digest(format!(
        "{}\n{}\n{changed}\n{at:?}",
        path.to_string_lossy(),
        about.len()
    ));
    let name: String = sum[..12].iter().map(|b| format!("{b:02x}")).collect();
    let frame = state.stills.join(format!("{name}.png"));
    let facts = state.stills.join(format!("{name}.json"));
    if !frame.is_file() || !facts.is_file() {
        let _one = state.looking.lock().unwrap();
        if !frame.is_file() || !facts.is_file() {
            let Ok(glance) = crate::glance::look(&path.to_string_lossy(), at, STILL_WIDTH, &frame)
            else {
                return not_found(stream);
            };
            let text = serde_json::to_string(&glance).unwrap_or_default();
            if std::fs::write(&facts, text).is_err() {
                return not_found(stream);
            }
        }
    }
    let (file, kind) = if picture {
        (&frame, "image/png")
    } else {
        (&facts, "application/json")
    };
    match std::fs::read(file) {
        Ok(body) => respond(stream, "200 OK", kind, &body, head),
        Err(_) => not_found(stream),
    }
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

/// What this computer is called, for a television to list it by.
pub fn computer_name() -> String {
    let asked = if cfg!(target_os = "macos") {
        mac_computer_name()
    } else if cfg!(windows) {
        // Not by running a program: that would flash a console window over the player.
        std::env::var("COMPUTERNAME").ok()
    } else {
        std::process::Command::new("hostname")
            .output()
            .ok()
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    asked
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Computer".into())
}

/// The name set in System Settings > General > Sharing. Asked of the system itself, not of
/// `scutil`: a program started from the App Store's sandbox would inherit it, and is let run
/// no other.
#[cfg(target_os = "macos")]
fn mac_computer_name() -> Option<String> {
    use std::ffi::{CStr, c_char, c_void};
    #[link(name = "SystemConfiguration", kind = "framework")]
    unsafe extern "C" {
        fn SCDynamicStoreCopyComputerName(
            store: *const c_void,
            encoding: *mut u32,
        ) -> *const c_void;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringGetCString(s: *const c_void, buf: *mut c_char, len: isize, encoding: u32) -> u8;
        fn CFRelease(cf: *const c_void);
    }
    const UTF8: u32 = 0x0800_0100;
    // SAFETY: a question with no store of our own (null asks the system's); the string it
    // gives is ours to release, and the buffer is as long as it is said to be.
    unsafe {
        let name = SCDynamicStoreCopyComputerName(std::ptr::null(), std::ptr::null_mut());
        if name.is_null() {
            return None;
        }
        let mut buf = [0 as c_char; 256];
        let ok = CFStringGetCString(name, buf.as_mut_ptr(), buf.len() as isize, UTF8) != 0;
        CFRelease(name);
        ok.then(|| {
            CStr::from_ptr(buf.as_ptr())
                .to_string_lossy()
                .trim()
                .to_string()
        })
    }
}

#[cfg(not(target_os = "macos"))]
fn mac_computer_name() -> Option<String> {
    None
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

    #[cfg(target_os = "macos")]
    #[test]
    fn the_mac_is_called_what_its_sharing_settings_say() {
        let scutil = std::process::Command::new("scutil")
            .args(["--get", "ComputerName"])
            .output()
            .expect("scutil");
        let name = String::from_utf8_lossy(&scutil.stdout).trim().to_string();
        assert!(!name.is_empty());
        assert_eq!(super::computer_name(), name);
    }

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
    fn a_keyed_sum_is_the_standard_one() {
        // RFC 4231, test case 2.
        assert_eq!(
            keyed("Jefe", "what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        // And what is made from a key says nothing a person could read the key from.
        let key = "0123456789abcdef0123456789abcdef";
        assert_eq!(television_id(key).len(), 16);
        assert!(!key.contains(&television_id(key)));
        assert_ne!(
            pass(key, "a", "b", "10.0.0.1:1"),
            pass(key, "a", "b", "10.0.0.2:1")
        );
    }

    #[test]
    fn a_request_sent_a_byte_at_a_time_runs_out_of_time() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let slow = thread::spawn(move || {
            let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            // Never the blank line that ends a request.
            for _ in 0..200 {
                if stream.write_all(b"G").is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
        });
        let (mut stream, _) = listener.accept().unwrap();
        let began = Instant::now();
        assert_eq!(read_request(&mut stream).unwrap(), None);
        let took = began.elapsed();
        assert!(
            took >= REQUEST_TIME && took < REQUEST_TIME + Duration::from_secs(3),
            "{took:?}"
        );
        drop(stream);
        let _ = slow.join();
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
        let hello = String::from_utf8_lossy(&body).into_owned();
        assert!(hello.contains("Test Mac"));
        let at = hello.find(r#""id":""#).unwrap() + 6;
        let id = hello[at..at + 16].to_string();
        let nobody = "0".repeat(32);
        assert!(
            get(port, &format!("/{id}/{nobody}/list"), None)
                .0
                .contains("404")
        );
        assert!(
            get(port, &format!("/{id}/{nobody}/file/0/One.mkv"), None)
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
        let seen = share.televisions();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].name, "Living room");
        assert_eq!(seen[0].id, television_id(&key));
        assert!(!seen[0].watching, "nothing has been read yet");

        // The key itself opens nothing: it is never what a television asks by.
        assert!(
            get(port, &format!("/{id}/{key}/list"), None)
                .0
                .contains("404")
        );
        assert!(get(port, &format!("/{key}/list"), None).0.contains("404"));

        // The computer proves that it holds the key, for the address it is spoken to at,
        // and the television works out its pass from the same numbers.
        let who = television_id(&key);
        let theirs = "c".repeat(32);
        let address = format!("127.0.0.1:{port}");
        let answer =
            String::from_utf8_lossy(&get(port, &format!("/prove?t={who}&n={theirs}"), None).1)
                .into_owned();
        let field = |name: &str, length: usize| {
            let at = answer.find(&format!(r#""{name}":""#)).expect("the field") + name.len() + 4;
            answer[at..at + length].to_string()
        };
        let ours = field("number", 32);
        assert_eq!(field("proof", 64), proof(&key, &theirs, &ours, &address));
        // Said to be at another address (someone passing the question on), it would not match.
        assert_ne!(
            field("proof", 64),
            proof(&key, &theirs, &ours, &format!("192.168.0.9:{port}"))
        );
        let token = pass(&key, &theirs, &ours, &address);
        // Someone who is not a television of this computer's gets no proof to look at.
        assert!(
            get(
                port,
                &format!("/prove?t={}&n={theirs}", "0".repeat(16)),
                None
            )
            .0
            .contains("404")
        );

        // With the pass: the folders, a folder's videos in the order of their names, and a film.
        let roots = String::from_utf8_lossy(&get(port, &format!("/{id}/{token}/list"), None).1)
            .into_owned();
        assert!(roots.contains(r#""name":"Films""#), "{roots}");
        // A folder is asked for by a name made from where it is, not by its place in a list.
        let at = roots.find(r#""path":""#).unwrap() + 8;
        let r = roots[at..at + 12].to_string();
        assert!(r.bytes().all(|b| b.is_ascii_hexdigit()), "{roots}");
        let films = String::from_utf8_lossy(&get(port, &format!("/{id}/{token}/list/{r}"), None).1)
            .into_owned();
        assert!(
            films.contains("One.mkv") && films.contains("Series"),
            "{films}"
        );
        assert!(
            !films.contains("notes.txt"),
            "what is no video is not listed: {films}"
        );
        let series =
            String::from_utf8_lossy(&get(port, &format!("/{id}/{token}/list/{r}/Series"), None).1)
                .into_owned();
        assert!(
            series.find("Episode 2").unwrap() < series.find("Episode 10").unwrap(),
            "{series}"
        );

        let (status, body) = get(port, &format!("/{id}/{token}/file/{r}/One.mkv"), None);
        assert!(status.contains("200"), "{status}");
        assert_eq!(body, b"0123456789");

        // Asking for proofs in the television's name, from many other addresses and far
        // more often than passes are kept, does not cost the television its pass.
        for round in 0..4 * MOST_PASSES {
            let from = IpAddr::from([192, 168, 7, (round % 200) as u8 + 2]);
            assert!(share.state.prove(&who, &theirs, &address, from).is_some());
        }
        assert!(share.state.passes.lock().unwrap().len() <= MOST_PASSES);
        assert!(
            get(port, &format!("/{id}/{token}/list"), None)
                .0
                .contains("200"),
            "the television's pass was pushed out"
        );
        // And the television asking again itself keeps its newest, the one in use among them.
        let mut newest = String::new();
        for round in 0..5 {
            let theirs = format!("{round:032x}");
            let answer =
                String::from_utf8_lossy(&get(port, &format!("/prove?t={who}&n={theirs}"), None).1)
                    .into_owned();
            let at = answer.find(r#""number":""#).unwrap() + 10;
            newest = pass(&key, &theirs, &answer[at..at + 32], &address);
        }
        let own = |state: &State| {
            let passes = state.passes.lock().unwrap();
            passes
                .iter()
                .filter(|pass| pass.who == who && pass.from.is_loopback())
                .count()
        };
        assert_eq!(own(&share.state), MOST_PASSES_OF_ONE);
        // Its older ones made room, the first among them.
        assert!(
            get(port, &format!("/{id}/{token}/list"), None)
                .0
                .contains("404")
        );
        let token = newest;
        assert!(
            get(port, &format!("/{id}/{token}/list"), None)
                .0
                .contains("200")
        );
        let (status, body) = get(
            port,
            &format!("/{id}/{token}/file/{r}/One.mkv"),
            Some("bytes=3-5"),
        );
        assert!(status.contains("206"), "{status}");
        assert_eq!(body, b"345");
        assert!(
            get(
                port,
                &format!("/{id}/{token}/file/{r}/One.mkv"),
                Some("bytes=50-")
            )
            .0
            .contains("416")
        );

        // And nothing else: not what is no film, not what lies outside, by any spelling.
        for target in [
            format!("/{id}/{token}/file/{r}/notes.txt"),
            format!("/{id}/{token}/about/{r}/notes.txt"),
            format!("/{id}/{token}/still/{r}/../outside.mkv"),
            // Ten bytes are no film: nothing to tell of it, and nothing kept.
            format!("/{id}/{token}/about/{r}/One.mkv"),
            format!("/{id}/{token}/file/{r}/../outside.mkv"),
            format!("/{id}/{token}/file/{r}/%2E%2E/outside.mkv"),
            format!("/{id}/{token}/file/{r}/..%2Foutside.mkv"),
            format!("/{id}/{token}/file/1/One.mkv"),
            format!("/{id}/{token}/file/{r}/link.mkv"),
            format!("/{id}/{token}/list/{r}/.."),
            format!("/{id}/{token}/file/{r}/Series"),
            format!("/{}/{token}/list", "f".repeat(16)),
        ] {
            let (status, body) = get(port, &target, None);
            assert!(status.contains("404"), "{target}: {status}");
            assert!(body.is_empty(), "{target}");
        }
        // Writing is not a thing it does.
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        write!(
            stream,
            "PUT /{id}/{token}/file/{r}/new.mkv HTTP/1.1\r\nContent-Length: 1\r\n\r\nx"
        )
        .unwrap();
        let mut answer = String::new();
        let _ = stream.read_to_string(&mut answer);
        assert!(answer.contains("405"), "{answer}");

        // A film was read a moment ago: the television is watching, and the computer has a
        // reason to stay awake.
        assert!(share.televisions()[0].watching);
        assert!(share.read_within(Duration::from_secs(600)));

        // A folder added while serving is listed at once, and the one already there keeps
        // the name it is asked for by; taken away, it is gone and the other stays.
        let more = base.join("More");
        std::fs::create_dir_all(&more).unwrap();
        std::fs::write(more.join("Two.mkv"), b"abc").unwrap();
        let films = base.join("Films");
        share.set_folders(&[more.clone(), films.clone(), films.clone()]);
        assert_eq!(
            share.folders().len(),
            2,
            "a folder named twice is served once"
        );
        let both = String::from_utf8_lossy(&get(port, &format!("/{id}/{token}/list"), None).1)
            .into_owned();
        assert!(
            both.contains(r#""name":"More""#) && both.contains(&r),
            "{both}"
        );
        assert!(
            get(port, &format!("/{id}/{token}/file/{r}/One.mkv"), None)
                .0
                .contains("200")
        );
        share.set_folders(&[more]);
        assert!(
            get(port, &format!("/{id}/{token}/file/{r}/One.mkv"), None)
                .0
                .contains("404")
        );
        share.set_folders(&[]);
        let none = String::from_utf8_lossy(&get(port, &format!("/{id}/{token}/list"), None).1)
            .into_owned();
        assert!(none.contains(r#""entries":[]"#), "{none}");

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

        // The next run knows the television; forgotten, its key is gone from the file, the
        // computer proves nothing to it and its passes open nothing.
        let share = Share::start("Test Mac", &[films], &store, Box::new(|_, _| false)).unwrap();
        let port = share.port();
        let address = format!("127.0.0.1:{port}");
        assert_eq!(share.televisions().len(), 1);
        let answer =
            String::from_utf8_lossy(&get(port, &format!("/prove?t={who}&n={theirs}"), None).1)
                .into_owned();
        let at = answer.find(r#""number":""#).unwrap() + 10;
        let token = pass(&key, &theirs, &answer[at..at + 32], &address);
        assert!(
            get(port, &format!("/{id}/{token}/list"), None)
                .0
                .contains("200")
        );
        share.forget(&who);
        assert!(share.televisions().is_empty());
        assert!(
            get(port, &format!("/{id}/{token}/list"), None)
                .0
                .contains("404")
        );
        assert!(
            get(port, &format!("/prove?t={who}&n={theirs}"), None)
                .0
                .contains("404")
        );
        drop(share);
        assert!(!std::fs::read_to_string(&store).unwrap().contains(&key));
        let _ = std::fs::remove_dir_all(base);
    }
}
