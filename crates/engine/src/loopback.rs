//! The one kind of address the engine connects to: http, on this machine's own loopback
//! interface.
//!
//! Another program of the person's (a download that is still going on) serves a video there,
//! and the player reads it as the data arrives. Everything else stays as it was: only files on
//! this machine are played, and no file can send the player anywhere. So the check is a
//! narrow one, and the type is the proof of it: [`Source::open_stream`](crate::Source) takes
//! nothing else.

/// An address that has been checked to be `http://` on `127.0.0.1`, `localhost` or `[::1]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loopback {
    url: String,
    /// Where the path begins in `url`: just past the host and the port.
    path: usize,
}

/// The names this machine is reached by on its loopback interface.
const HOSTS: [&str; 3] = ["127.0.0.1", "localhost", "[::1]"];

impl Loopback {
    /// The address, if `text` is one of this kind, written the plain way: `http://`, then
    /// one of the three names exactly, then a port or none, then a path or none.
    ///
    /// Anything that could be read two ways is refused rather than worked out: a name and
    /// password before the host (`http://127.0.0.1@elsewhere/`), other spellings of the same
    /// numbers, capital letters, spaces. `https` is refused too: nothing on the loopback
    /// interface needs it, and it would be one more thing allowed to connect.
    pub fn parse(text: &str) -> Option<Loopback> {
        let rest = text.strip_prefix("http://")?;
        if text.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return None;
        }
        // The host and the port end where FFmpeg takes them to end.
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (authority, after) = rest.split_at(end);
        if !(after.is_empty() || after.starts_with('/')) {
            return None;
        }
        let host = HOSTS.iter().find(|host| authority.starts_with(**host))?;
        match authority[host.len()..].strip_prefix(':') {
            Some(port) => {
                let digits = !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit());
                if !digits || port.len() > 5 || !(1..=65535).contains(&port.parse::<u32>().ok()?) {
                    return None;
                }
            }
            // No port, and nothing else after the name either.
            None if authority.len() == host.len() => {}
            None => return None,
        }
        Some(Loopback {
            url: text.to_string(),
            path: "http://".len() + end,
        })
    }

    /// The whole address, as it was given.
    pub fn as_str(&self) -> &str {
        &self.url
    }

    /// The port it names, or 80 when it names none.
    pub fn port(&self) -> u16 {
        let authority = &self.url["http://".len()..self.path];
        authority
            .rsplit_once(':')
            .filter(|(host, _)| HOSTS.contains(host))
            .and_then(|(_, port)| port.parse().ok())
            .unwrap_or(80)
    }

    /// What follows the host and the port, without a question part: `/key/film.mkv`, or
    /// nothing. Still written as in the address (`%20` for a space).
    pub fn path(&self) -> &str {
        let path = &self.url[self.path..];
        &path[..path.find(['?', '#']).unwrap_or(path.len())]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_on_this_machine_is_taken() {
        for address in [
            "http://127.0.0.1:53211/0123/abcd/0/Sintel.mp4",
            "http://localhost:8080/film.mkv",
            "http://[::1]:9/a%20film.mkv",
            "http://127.0.0.1/film.mkv",
            "http://127.0.0.1:1",
            "http://localhost",
        ] {
            let parsed = Loopback::parse(address);
            assert_eq!(parsed.as_ref().map(Loopback::as_str), Some(address));
        }
    }

    #[test]
    fn the_path_and_the_port_are_told_apart() {
        let address = Loopback::parse("http://[::1]:53211/key/a%20film.mkv?x=1#y").unwrap();
        assert_eq!(address.port(), 53211);
        assert_eq!(address.path(), "/key/a%20film.mkv");
        let bare = Loopback::parse("http://localhost").unwrap();
        assert_eq!((bare.port(), bare.path()), (80, ""));
    }

    #[test]
    fn other_machines_are_refused_however_they_are_dressed() {
        for address in [
            "http://example.com/film.mkv",
            "http://192.168.1.20:8080/film.mkv",
            // Read by a careless eye as this machine.
            "http://127.0.0.1.example.com/film.mkv",
            "http://localhost.example.com/film.mkv",
            "http://127.0.0.1:80@example.com/film.mkv",
            "http://127.0.0.1@example.com/film.mkv",
            "http://example.com/127.0.0.1/film.mkv",
            "http://example.com#@127.0.0.1/film.mkv",
            "http://127.0.0.1\\@example.com/film.mkv",
            // Other loopback spellings are not worked out, and so not allowed.
            "http://127.0.0.2/film.mkv",
            "http://127.1/film.mkv",
            "http://0x7f.0.0.1/film.mkv",
            "http://2130706433/film.mkv",
            "http://[::1%25en0]/film.mkv",
            "http://[::ffff:127.0.0.1]/film.mkv",
            "http://LOCALHOST/film.mkv",
            "http://0.0.0.0/film.mkv",
        ] {
            assert_eq!(Loopback::parse(address), None, "{address}");
        }
    }

    #[test]
    fn other_protocols_are_refused() {
        for address in [
            "https://127.0.0.1:8443/film.mkv",
            "HTTP://127.0.0.1/film.mkv",
            "rtsp://127.0.0.1/film",
            "ftp://localhost/film.mkv",
            "tcp://127.0.0.1:9000",
            "file:http://127.0.0.1/film.mkv",
            "concat:http://127.0.0.1/a|http://127.0.0.1/b",
            "//127.0.0.1/film.mkv",
            "127.0.0.1:8080/film.mkv",
            "/films/http://127.0.0.1/film.mkv",
            "film.mkv",
            "",
        ] {
            assert_eq!(Loopback::parse(address), None, "{address}");
        }
    }

    #[test]
    fn a_port_must_be_one_and_nothing_may_hide_in_the_address() {
        for address in [
            "http://127.0.0.1:/film.mkv",
            "http://127.0.0.1:0/film.mkv",
            "http://127.0.0.1:65536/film.mkv",
            "http://127.0.0.1:80a/film.mkv",
            "http://127.0.0.1:+80/film.mkv",
            "http://127.0.0.1:000080/film.mkv",
            "http://127.0.0.1?film.mkv",
            "http://127.0.0.1:80/film.mkv\r\nHost: example.com",
            "http://127.0.0.1:80/a film.mkv",
            " http://127.0.0.1:80/film.mkv",
        ] {
            assert_eq!(Loopback::parse(address), None, "{address}");
        }
    }
}
