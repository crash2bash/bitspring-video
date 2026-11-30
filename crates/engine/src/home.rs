//! The second kind of address the engine connects to: http, on a computer of the home network.
//!
//! The person's own computer serves their films there (see the player's `share`), and a
//! television plays them. The rule that nothing can send the player anywhere stays: such an
//! address is only ever made from what the person chose in the interface, of a computer they
//! have approved; and whatever the text says, it is taken only when it is a plain number of
//! a private network. No names are looked up, and nothing outside the home can be written
//! this way.

/// An address that has been checked to be `http://` at a numbered host of a private IPv4
/// network (`10.x.x.x`, `172.16`–`31.x.x`, `192.168.x.x`, `169.254.x.x`), with a port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Home {
    url: String,
    /// Where the path begins in `url`: just past the host and the port.
    path: usize,
}

impl Home {
    /// The address, if `text` is one of this kind, written the plain way: `http://`, four
    /// numbers with dots, a colon and a port, then a path or none.
    ///
    /// As with [`Loopback`](crate::Loopback), anything that could be read two ways is
    /// refused: a name and password before the host, numbers written otherwise than in
    /// tens (`0300.0250.0.1`, `0xC0A80001`), a host by name.
    pub fn parse(text: &str) -> Option<Home> {
        let rest = text.strip_prefix("http://")?;
        if text.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return None;
        }
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (authority, after) = rest.split_at(end);
        if !(after.is_empty() || after.starts_with('/')) {
            return None;
        }
        let (host, port) = authority.split_once(':')?;
        let digits = !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit());
        if !digits || port.len() > 5 || !(1..=65535).contains(&port.parse::<u32>().ok()?) {
            return None;
        }
        let mut numbers = [0u8; 4];
        let mut parts = host.split('.');
        for number in &mut numbers {
            let part = parts.next()?;
            // One to three digits, and no nought in front: 010 is eight to some readers.
            let plain = !part.is_empty()
                && part.len() <= 3
                && part.bytes().all(|b| b.is_ascii_digit())
                && (part.len() == 1 || !part.starts_with('0'));
            if !plain {
                return None;
            }
            *number = part.parse().ok()?;
        }
        if parts.next().is_some() {
            return None;
        }
        let private = match numbers {
            [10, ..] => true,
            [172, second, ..] => (16..=31).contains(&second),
            [192, 168, ..] => true,
            [169, 254, ..] => true,
            _ => false,
        };
        private.then(|| Home {
            url: text.to_string(),
            path: "http://".len() + end,
        })
    }

    /// The whole address, as it was given.
    pub fn as_str(&self) -> &str {
        &self.url
    }

    /// The host and the port: `192.168.0.5:47800`.
    pub fn host(&self) -> &str {
        &self.url["http://".len()..self.path]
    }

    /// What follows the host and the port, without a question part. Still written as in the
    /// address (`%20` for a space).
    pub fn path(&self) -> &str {
        let path = &self.url[self.path..];
        &path[..path.find(['?', '#']).unwrap_or(path.len())]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_private_network_address_is_taken() {
        for address in [
            "http://192.168.0.5:47800/key/file/0/film.mkv",
            "http://10.0.0.2:8080",
            "http://172.16.4.1:1/a",
            "http://172.31.255.254:65535/a?b",
            "http://169.254.10.20:47800/",
        ] {
            assert!(Home::parse(address).is_some(), "{address}");
        }
        let home = Home::parse("http://192.168.0.5:47800/key/file/0/film%20one.mkv?x=1").unwrap();
        assert_eq!(home.host(), "192.168.0.5:47800");
        assert_eq!(home.path(), "/key/file/0/film%20one.mkv");
    }

    #[test]
    fn nothing_outside_the_home_can_be_written_as_one() {
        for address in [
            "http://8.8.8.8:80/film.mkv",
            "http://172.32.0.1:80/",
            "http://172.15.0.1:80/",
            "http://192.169.0.1:80/",
            "http://127.0.0.1:80/",
            "http://192.168.0.5/film.mkv",
            "http://192.168.0.5:0/",
            "http://192.168.0.5:99999/",
            "http://192.168.0.5:80@example.com/",
            "http://user@192.168.0.5:80/",
            "http://192.168.0.5.example.com:80/",
            "http://example.com:80/",
            "http://192.168.0:80/",
            "http://192.168.0.5.1:80/",
            "http://192.168.00.5:80/",
            "http://0300.0250.0.5:80/",
            "http://0xC0A80005:80/",
            "http://3232235525:80/",
            "http://192.168.0.256:80/",
            "http://[::ffff:192.168.0.5]:80/",
            "https://192.168.0.5:443/",
            "http://192.168.0.5:80 /a",
            "http://192.168.0.5:80\n/a",
            "/films/film.mkv",
        ] {
            assert_eq!(Home::parse(address), None, "{address}");
        }
    }
}
