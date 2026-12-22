//! Passwords for firmware updates and the setup page: what is allowed, comparing without telling where a guess went
//! wrong, and refusing everything for a minute after five wrong tries in a row.

/// Wrong tries in a row before the lock.
pub const MAX_FAILS: u8 = 5;
/// How long everything is then refused.
pub const LOCK_MS: u64 = 60_000;

/// 8 to 64 printable ASCII characters.
#[must_use]
pub fn valid_password(password: &str) -> bool {
    (8..=64).contains(&password.len()) && password.bytes().all(|b| (0x20..=0x7E).contains(&b))
}

/// Equality whose running time does not depend on where the first difference is.
#[must_use]
pub fn same_secret(a: &[u8], b: &[u8]) -> bool {
    let mut difference = a.len() ^ b.len();
    for (&x, &y) in a.iter().zip(b) {
        difference |= usize::from(x ^ y);
    }
    difference == 0
}

/// The answer to one try.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attempt {
    /// The password is right.
    Right,
    /// Wrong, or no password is set.
    Wrong,
    /// Too many wrong tries: nothing is accepted for now.
    Locked,
}

/// Counts wrong tries. Times are milliseconds since start.
#[derive(Clone, Copy, Debug, Default)]
pub struct Lockout {
    fails: u8,
    until_ms: Option<u64>,
}

impl Lockout {
    /// Checks `given` against the stored password.
    pub fn attempt(&mut self, given: &str, stored: &str, now_ms: u64) -> Attempt {
        if self.until_ms.is_some_and(|until| now_ms < until) {
            return Attempt::Locked;
        }
        self.until_ms = None;
        if !stored.is_empty() && same_secret(given.as_bytes(), stored.as_bytes()) {
            self.fails = 0;
            return Attempt::Right;
        }
        self.fails += 1;
        if self.fails >= MAX_FAILS {
            self.fails = 0;
            self.until_ms = Some(now_ms.saturating_add(LOCK_MS));
            return Attempt::Locked;
        }
        Attempt::Wrong
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_rules() {
        assert!(valid_password("12345678"));
        assert!(valid_password("a b !~ c"));
        assert!(!valid_password("1234567"));
        assert!(!valid_password(&"x".repeat(65)));
        assert!(!valid_password("abcdefg\n"));
    }

    #[test]
    fn five_wrong_tries_lock_for_a_minute() {
        let mut lock = Lockout::default();
        for _ in 0..4 {
            assert_eq!(lock.attempt("nope", "secret-1", 0), Attempt::Wrong);
        }
        assert_eq!(lock.attempt("nope", "secret-1", 1_000), Attempt::Locked);
        assert_eq!(lock.attempt("secret-1", "secret-1", 60_999), Attempt::Locked);
        assert_eq!(lock.attempt("secret-1", "secret-1", 61_000), Attempt::Right);
    }

    #[test]
    fn a_right_try_starts_the_count_again_and_no_password_matches_nothing() {
        let mut lock = Lockout::default();
        for _ in 0..4 {
            assert_eq!(lock.attempt("x", "secret-1", 0), Attempt::Wrong);
        }
        assert_eq!(lock.attempt("secret-1", "secret-1", 0), Attempt::Right);
        assert_eq!(lock.attempt("x", "secret-1", 0), Attempt::Wrong);
        assert_eq!(lock.attempt("", "", 0), Attempt::Wrong);
    }
}
