//! A video that another program on this machine is still downloading.
//!
//! BitSpring Torrent serves any file of a torrent, while it downloads, at an address on the
//! loopback interface: `http://127.0.0.1:<port>/<key>/<info hash>/<file index>/<file name>`.
//! Given such an address in place of a file, the player plays it: it reads what has arrived,
//! and waits where the download has not reached yet.
//!
//! Such an address is taken only from the person (the command line, or the program that
//! started the player): never from inside a file or a playlist. And it is not a path:
//! there is no folder around it to gather other videos from, and nothing beside it to look
//! for subtitles or sound in.

use bsv_engine::{Home, Loopback};

/// What was opened, when it is an address rather than a file.
#[derive(Clone, Debug, PartialEq)]
pub struct Stream {
    pub address: Loopback,
    /// What to call it: the file's name, from the end of the address.
    pub name: String,
    /// What the history knows it by, when the address says which video it is.
    pub remembered_as: Option<String>,
}

/// What the person gave, as a stream to play: [`recognise`]d, except in the App Store's
/// build, which plays no torrent's download (guideline 5.2.3); there such an address is no
/// more than a file that is not there.
pub fn to_play(text: &str) -> Option<Stream> {
    if cfg!(feature = "app-store") {
        None
    } else {
        recognise(text)
    }
}

/// The stream `text` is the address of, if it is one: an http address on this machine.
pub fn recognise(text: &str) -> Option<Stream> {
    let address = Loopback::parse(text)?;
    let name = name_in(address.path()).unwrap_or_else(|| text.to_string());
    let remembered_as = history_key(address.path());
    Some(Stream {
        address,
        name,
        remembered_as,
    })
}

/// A film on a computer of the home network, served by the player there (see `share`) at
/// `http://<address>:<port>/<computer>/<pass>/file/<folder>/<path>`: the computer's name for
/// itself, then what this television is admitted by for the time being.
#[derive(Clone, Debug, PartialEq)]
pub struct Shared {
    pub address: Home,
    /// What to call it: the file's name.
    pub name: String,
    /// What the history knows it by: which computer, and the path there. The computer's
    /// address and the pass are left out: a network hands addresses out anew, and a pass
    /// lasts some hours.
    pub remembered_as: String,
}

/// The shared film `text` is the address of, if it is one. Such an address is taken only
/// from what the person chose in the interface, of a computer they have paired with: never
/// from the command line, a file or a playlist.
pub fn recognise_shared(text: &str) -> Option<Shared> {
    let address = Home::parse(text)?;
    let mut parts = address.path().strip_prefix('/')?.splitn(4, '/');
    let (computer, pass, what, path) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let hex = |text: &str, length: usize| {
        text.len() == length && text.bytes().all(|b| b.is_ascii_hexdigit())
    };
    if !hex(computer, 16) || !hex(pass, 32) || what != "file" || path.is_empty() {
        return None;
    }
    let name = name_in(address.path())?;
    let remembered_as = format!(
        "shared-{}-{}",
        computer.to_ascii_lowercase(),
        crate::queue::unescape(path)
    );
    Some(Shared {
        address,
        name,
        remembered_as,
    })
}

/// The file's name: the last part of the path, with `%20` turned back into a space. The
/// name is the sender's to choose, so nothing in it is allowed to act as more than a name:
/// what it holds of folders is cut away and control characters are left out.
fn name_in(path: &str) -> Option<String> {
    let last = path.rsplit('/').next().unwrap_or_default();
    let decoded = crate::queue::unescape(last);
    let name: String = decoded
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// What a stream is remembered by: the torrent's info hash and the file's number in it.
///
/// The port and the key at the front of the address are made anew every time the torrent
/// program starts, so they cannot be part of it; the name at the end may be left out or
/// spelled another way. An address of any other shape does not say which video it is (the
/// same path on another port may be another film), so nothing is remembered for it.
fn history_key(path: &str) -> Option<String> {
    let mut parts = path.strip_prefix('/')?.split('/');
    let (key, hash, index) = (parts.next()?, parts.next()?, parts.next()?);
    let hex =
        |text: &str, len: usize| text.len() == len && text.bytes().all(|b| b.is_ascii_hexdigit());
    let numbered =
        !index.is_empty() && index.len() <= 9 && index.bytes().all(|b| b.is_ascii_digit());
    // At most the name after these three.
    if !hex(key, 32) || !hex(hash, 40) || !numbered || parts.nth(1).is_some() {
        return None;
    }
    let index: u32 = index.parse().ok()?;
    Some(format!("torrent-{}-{index}", hash.to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_app_store_build_plays_no_stream() {
        let address = "http://127.0.0.1:8090/k/08ada5a7a6183aae1e09d831df6748d566095a10/1/Film.mkv";
        assert_eq!(
            super::to_play(address).is_some(),
            !cfg!(feature = "app-store")
        );
    }

    use super::*;

    const KEY: &str = "0123456789abcdef0123456789abcdef";
    const HASH: &str = "08ada5a7a6183aae1e09d831df6748d566095a10";

    #[test]
    fn a_stream_address_is_recognised_and_a_file_is_not() {
        let address = format!("http://127.0.0.1:53211/{KEY}/{HASH}/1/Sintel.mp4");
        let stream = recognise(&address).expect("a stream");
        assert_eq!(stream.address.as_str(), address);
        assert_eq!(stream.name, "Sintel.mp4");
        assert!(recognise("http://localhost:8080/film.mkv").is_some());
        assert!(recognise("http://[::1]:8080/film.mkv").is_some());
        for other in [
            "/films/Sintel.mp4",
            "Sintel.mp4",
            "C:\\films\\Sintel.mp4",
            "file:///films/Sintel.mp4",
            "https://127.0.0.1:53211/Sintel.mp4",
            "http://example.com/Sintel.mp4",
            "http://127.0.0.1@example.com/Sintel.mp4",
            "rtsp://127.0.0.1/Sintel",
        ] {
            assert_eq!(recognise(other), None, "{other}");
        }
    }

    #[test]
    fn the_title_is_the_file_name_as_a_person_wrote_it() {
        let title = |end: &str| {
            recognise(&format!("http://127.0.0.1:1/{KEY}/{HASH}/0/{end}"))
                .unwrap()
                .name
        };
        assert_eq!(title("Sintel.mp4"), "Sintel.mp4");
        assert_eq!(
            title("Big%20Buck%20Bunny%20%5B1080p%5D.mkv"),
            "Big Buck Bunny [1080p].mkv"
        );
        assert_eq!(title("%D0%A4%D0%B8%D0%BB%D1%8C%D0%BC.mkv"), "Фильм.mkv");
        assert_eq!(title("Sintel.mp4?download=1"), "Sintel.mp4");
        // A name cannot pass for a path, or carry a line of its own into the terminal.
        assert_eq!(title("..%2F..%2Fsecret.mkv"), "secret.mkv");
        assert_eq!(title("a%5Cb.mkv"), "b.mkv");
        assert_eq!(title("one%0Atwo.mkv"), "onetwo.mkv");
    }

    #[test]
    fn a_shared_film_is_known_by_its_computer_and_its_path() {
        const COMPUTER: &str = "d63afd912d849fa8";
        let at = |host: &str, computer: &str, pass: &str, path: &str| {
            recognise_shared(&format!("http://{host}/{computer}/{pass}/file/{path}"))
        };
        let film = at(
            "192.168.0.5:47800",
            COMPUTER,
            KEY,
            "0/Series/Episode%202.mkv",
        )
        .expect("a shared film");
        assert_eq!(film.name, "Episode 2.mkv");
        assert_eq!(
            film.remembered_as,
            format!("shared-{COMPUTER}-0/Series/Episode 2.mkv")
        );
        // The computer was given another address, and the television another pass: still
        // the same film.
        let other_pass = "f".repeat(32);
        let later = at(
            "10.0.0.7:50123",
            COMPUTER,
            &other_pass,
            "0/Series/Episode%202.mkv",
        )
        .unwrap();
        assert_eq!(later.remembered_as, film.remembered_as);
        // Another film, and the same path on another computer, are other films.
        assert_ne!(
            at(
                "192.168.0.5:47800",
                COMPUTER,
                KEY,
                "0/Series/Episode%203.mkv"
            )
            .unwrap()
            .remembered_as,
            film.remembered_as
        );
        assert_ne!(
            at(
                "192.168.0.5:47800",
                "0000000000000000",
                KEY,
                "0/Series/Episode%202.mkv"
            )
            .unwrap()
            .remembered_as,
            film.remembered_as
        );
        // Not at home, not a film's address, not on this machine: not one of these.
        for address in [
            format!("http://8.8.8.8:47800/{COMPUTER}/{KEY}/file/0/a.mkv"),
            format!("http://127.0.0.1:47800/{COMPUTER}/{KEY}/file/0/a.mkv"),
            format!("http://192.168.0.5:47800/{COMPUTER}/{KEY}/list/0"),
            format!("http://192.168.0.5:47800/{COMPUTER}/{KEY}/file/"),
            format!("http://192.168.0.5:47800/{KEY}/file/0/a.mkv"),
            format!("http://192.168.0.5:47800/{COMPUTER}/short/file/0/a.mkv"),
            format!("http://192.168.0.5/{COMPUTER}/{KEY}/file/0/a.mkv"),
        ] {
            assert_eq!(recognise_shared(&address), None, "{address}");
        }
        // And the other way: what the command line takes as a stream never reaches a home.
        assert_eq!(
            recognise(&format!(
                "http://192.168.0.5:47800/{COMPUTER}/{KEY}/file/0/a.mkv"
            )),
            None
        );
    }

    #[test]
    fn an_address_without_a_name_is_called_by_itself() {
        for address in [
            "http://127.0.0.1:8080",
            "http://127.0.0.1:8080/",
            "http://127.0.0.1:8080/films/",
            "http://127.0.0.1:8080/%20",
        ] {
            assert_eq!(recognise(address).unwrap().name, address);
        }
    }

    #[test]
    fn a_torrent_file_is_remembered_whatever_the_port_and_the_key() {
        let key = |address: String| recognise(&address).unwrap().remembered_as;
        let first = key(format!("http://127.0.0.1:53211/{KEY}/{HASH}/1/Sintel.mp4"));
        assert_eq!(first, Some(format!("torrent-{HASH}-1")));
        // The torrent program was started again: another port, another key, the same film.
        let other_key = "ffffffffffffffffffffffffffffffff";
        assert_eq!(
            key(format!(
                "http://localhost:40000/{other_key}/{HASH}/1/Sintel.mp4"
            )),
            first
        );
        // Its name left out, spelled otherwise, or the hash in capitals: still the same film.
        assert_eq!(key(format!("http://127.0.0.1:1/{KEY}/{HASH}/1")), first);
        assert_eq!(
            key(format!(
                "http://127.0.0.1:1/{KEY}/{HASH}/01/sintel%20(2010).mp4"
            )),
            first
        );
        assert_eq!(
            key(format!(
                "http://127.0.0.1:1/{KEY}/{}/1/Sintel.mp4",
                HASH.to_uppercase()
            )),
            first
        );
        // Another file of the torrent, and another torrent, are other films.
        assert_ne!(
            key(format!("http://127.0.0.1:53211/{KEY}/{HASH}/2/Sintel.mp4")),
            first
        );
        let other = "a".repeat(40);
        assert_ne!(
            key(format!("http://127.0.0.1:53211/{KEY}/{other}/1/Sintel.mp4")),
            first
        );
    }

    #[test]
    fn an_address_of_another_shape_is_played_but_not_remembered() {
        for address in [
            "http://127.0.0.1:8080/film.mkv".to_string(),
            "http://127.0.0.1:8080/".to_string(),
            format!("http://127.0.0.1:8080/{HASH}/1/film.mkv"),
            format!("http://127.0.0.1:8080/{KEY}/{HASH}/one/film.mkv"),
            format!("http://127.0.0.1:8080/{KEY}/{HASH}/1/folder/film.mkv"),
            format!("http://127.0.0.1:8080/{KEY}/{}/1/film.mkv", &HASH[1..]),
        ] {
            let stream = recognise(&address).expect("a stream");
            assert_eq!(stream.remembered_as, None, "{address}");
        }
    }
}
