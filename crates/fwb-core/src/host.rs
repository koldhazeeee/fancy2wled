//! Addresses typed or pasted into the setup page.

use core::net::Ipv4Addr;

/// The longest WLED address accepted.
pub const MAX_HOST: usize = 63;

/// Tidies a pasted address so that `  HTTP://Wled-Ceiling.local/ ` becomes `wled-ceiling.local`: spaces around it, an
/// `http://` or `https://`, everything from the first `/`, `?` or `#`, a `:80` port, trailing dots and upper case go.
/// `None` when the result does not fit `out`.
#[must_use]
pub fn normalize<'a>(input: &str, out: &'a mut [u8]) -> Option<&'a str> {
    let space = |c: char| matches!(c, ' ' | '\t' | '\r' | '\n');
    let mut rest = input.trim_start_matches(space).as_bytes();
    for scheme in [&b"http://"[..], b"https://"] {
        if rest
            .get(..scheme.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
        {
            rest = rest.get(scheme.len()..)?;
            break;
        }
    }
    let mut length = 0;
    for &byte in rest.iter().take_while(|&&b| !matches!(b, b'/' | b'?' | b'#')) {
        *out.get_mut(length)? = byte.to_ascii_lowercase();
        length += 1;
    }
    let trimmed = |out: &[u8], mut length: usize| {
        while length > 0 && out.get(length - 1).is_some_and(|&c| space(char::from(c)) || c == b'.') {
            length -= 1;
        }
        length
    };
    length = trimmed(out, length);
    // the board always talks to port 80
    if out.get(..length)?.ends_with(b":80") {
        length -= 3;
    }
    length = trimmed(out, length);
    core::str::from_utf8(out.get(..length)?).ok()
}

/// A dotted IPv4 address and nothing else: four numbers of 0 to 255, without leading zeros.
#[must_use]
pub fn parse_ipv4(text: &str) -> Option<Ipv4Addr> {
    text.parse().ok()
}

/// An address a single device could send from (the setup page's "only accept this box"): not 0.0.0.0 (which would
/// accept anyone), not loopback, not multicast or reserved.
#[must_use]
pub fn valid_sender(text: &str) -> bool {
    parse_ipv4(text).is_some_and(|a| {
        let [first, ..] = a.octets();
        first != 0 && first != 127 && first < 224
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_addresses_are_tidied() {
        let mut out = [0; MAX_HOST];
        for (input, want) in [
            ("  HTTP://Wled-Ceiling.local/ ", "wled-ceiling.local"),
            ("https://192.0.2.10:80/json?x#y", "192.0.2.10"),
            ("wled.local.", "wled.local"),
            ("wled.local:8080", "wled.local:8080"),
            ("   ", ""),
        ] {
            assert_eq!(normalize(input, &mut out), Some(want), "{input}");
        }
        assert_eq!(normalize("1234567", &mut [0; 7]), Some("1234567"));
        assert_eq!(normalize("12345678", &mut [0; 7]), None);
    }

    #[test]
    fn only_plain_addresses_parse() {
        for good in ["0.0.0.0", "255.255.255.255", "192.0.2.10"] {
            assert!(parse_ipv4(good).is_some(), "{good}");
        }
        for bad in [
            "01.2.3.4",
            "1.2.3",
            "1.2.3.4.5",
            "1.2.3.256",
            " 1.2.3.4",
            "1.2.3.4 ",
            "a.b.c.d",
            "1..2.3",
            "",
        ] {
            assert!(parse_ipv4(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn who_can_be_locked_to() {
        assert!(valid_sender("192.0.2.10") && valid_sender("223.1.1.1"));
        for bad in ["0.0.0.0", "127.0.0.1", "224.0.0.1", "255.255.255.255", "wled.local"] {
            assert!(!valid_sender(bad), "{bad}");
        }
    }
}
