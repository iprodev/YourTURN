//! What keeps strangers from wearing the server out: signed nonces, a pause
//! for addresses that keep guessing passwords, and a limit on answers to
//! requests nobody has proven to come from where they claim.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::net::{IpAddr, Ipv6Addr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ring::hmac;
use subtle::ConstantTimeEq;
use tokio::time::Instant;

/// How long a nonce is accepted.
pub const NONCE_LIFETIME: Duration = Duration::from_secs(3600);

/// RFC 8489 section 9.2: the nonce cookie, then the security features in
/// base64 (`80 00 00`: password algorithms are announced).
const NONCE_PREFIX: &str = "obMatJos2gAAA";
/// Bytes of the signature kept in a nonce.
const NONCE_MAC: usize = 12;
/// Addresses whose failed logins are remembered at a time.
const LOGIN_TABLE: usize = 8192;
/// A pause never gets longer than this.
const LONGEST_PAUSE: Duration = Duration::from_secs(15 * 60);
/// A quiet address is forgotten (and with it how often it was paused).
const FORGET_AFTER: Duration = Duration::from_secs(30 * 60);
const ANSWER_SLOTS: usize = 4096;

/// The limits a server enforces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Failed logins one address may make within [`Limits::login_window`]
    /// before logins from it are ignored for a while. 0 = no limit.
    pub login_failures: u32,
    pub login_window: Duration,
    /// Answers per second one address gets to requests without valid
    /// credentials, on listeners that cannot know where a request really
    /// came from (UDP). 0 = no limit.
    pub answers_per_second: u32,
    /// Permissions one allocation may hold.
    pub max_permissions: usize,
    /// Channels one allocation may bind.
    pub max_channels: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            login_failures: 30,
            login_window: Duration::from_secs(60),
            answers_per_second: 200,
            max_permissions: 256,
            max_channels: 256,
        }
    }
}

/// The address a client is counted under: an IPv4 address on its own, an
/// IPv6 address by its /64, which is what one customer gets.
pub fn client_group(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(v6) => {
            let s = v6.segments();
            IpAddr::V6(Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
        }
        v4 => v4,
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Nonces that are signed instead of stored.
///
/// A nonce says until when it is good and is signed, together with the
/// address it was sent to, with a key only this server run knows. Checking
/// one is a single HMAC; handing out a million of them costs no memory.
pub(crate) struct Nonces {
    key: hmac::Key,
}

impl Nonces {
    pub fn new() -> Self {
        let secret: [u8; 32] = rand::random();
        Self {
            key: hmac::Key::new(hmac::HMAC_SHA256, &secret),
        }
    }

    fn mac(&self, expiry: u32, ip: IpAddr) -> [u8; NONCE_MAC] {
        let ip = match ip.to_canonical() {
            IpAddr::V4(v4) => v4.to_ipv6_mapped().octets(),
            IpAddr::V6(v6) => v6.octets(),
        };
        let mut data = [0u8; 20];
        data[..4].copy_from_slice(&expiry.to_be_bytes());
        data[4..].copy_from_slice(&ip);
        let tag = hmac::sign(&self.key, &data);
        let mut mac = [0u8; NONCE_MAC];
        mac.copy_from_slice(&tag.as_ref()[..NONCE_MAC]);
        mac
    }

    /// A nonce for a client at `ip`.
    pub fn issue(&self, ip: IpAddr) -> String {
        self.issue_at(ip, unix_now())
    }

    fn issue_at(&self, ip: IpAddr, now: u64) -> String {
        use std::fmt::Write as _;
        let expiry = now.saturating_add(NONCE_LIFETIME.as_secs()) as u32;
        let mut nonce = String::with_capacity(NONCE_PREFIX.len() + 8 + 2 * NONCE_MAC);
        nonce.push_str(NONCE_PREFIX);
        let _ = write!(nonce, "{expiry:08x}");
        for byte in self.mac(expiry, ip) {
            let _ = write!(nonce, "{byte:02x}");
        }
        nonce
    }

    /// Whether `nonce` was issued by this server to `ip` and is still good.
    pub fn is_valid(&self, nonce: &str, ip: IpAddr) -> bool {
        self.is_valid_at(nonce, ip, unix_now())
    }

    fn is_valid_at(&self, nonce: &str, ip: IpAddr, now: u64) -> bool {
        let Some(rest) = nonce.strip_prefix(NONCE_PREFIX) else {
            return false;
        };
        if rest.len() != 8 + 2 * NONCE_MAC || !rest.is_ascii() {
            return false;
        }
        let Ok(expiry) = u32::from_str_radix(&rest[..8], 16) else {
            return false;
        };
        let mut given = [0u8; NONCE_MAC];
        for (i, byte) in given.iter_mut().enumerate() {
            let Ok(value) = u8::from_str_radix(&rest[8 + 2 * i..10 + 2 * i], 16) else {
                return false;
            };
            *byte = value;
        }
        if !bool::from(self.mac(expiry, ip).ct_eq(&given)) {
            return false;
        }
        u64::from(expiry) > now
    }
}

struct Attempts {
    window_start: Instant,
    failures: u32,
    /// How often this address has been paused.
    strikes: u32,
    paused_until: Option<Instant>,
}

/// Counts failed logins per address and pauses addresses that keep failing.
pub(crate) struct Logins {
    limit: u32,
    window: Duration,
    table: Mutex<HashMap<IpAddr, Attempts>>,
}

impl Logins {
    pub fn new(limit: u32, window: Duration) -> Self {
        Self {
            limit,
            window,
            table: Mutex::new(HashMap::new()),
        }
    }

    fn table(&self) -> std::sync::MutexGuard<'_, HashMap<IpAddr, Attempts>> {
        self.table.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Whether logins from `ip` are being ignored right now.
    pub fn paused(&self, ip: IpAddr) -> bool {
        if self.limit == 0 {
            return false;
        }
        let now = Instant::now();
        self.table()
            .get(&client_group(ip))
            .and_then(|a| a.paused_until)
            .is_some_and(|until| now < until)
    }

    /// Records a failed login. Returns for how long the address is paused,
    /// if this failure was one too many.
    pub fn failed(&self, ip: IpAddr) -> Option<Duration> {
        if self.limit == 0 {
            return None;
        }
        let now = Instant::now();
        let window = self.window;
        let mut table = self.table();
        if table.len() >= LOGIN_TABLE {
            table.retain(|_, a| {
                let busy_until = a.paused_until.unwrap_or(a.window_start + window);
                now < busy_until + FORGET_AFTER
            });
            if table.len() >= LOGIN_TABLE {
                // More guessing addresses than can be told apart: start over
                // rather than let the table grow.
                table.clear();
            }
        }
        let attempts = table.entry(client_group(ip)).or_insert(Attempts {
            window_start: now,
            failures: 0,
            strikes: 0,
            paused_until: None,
        });
        let quiet_since = attempts.paused_until.unwrap_or(attempts.window_start);
        if now.duration_since(quiet_since) >= FORGET_AFTER {
            attempts.strikes = 0;
        }
        if now.duration_since(attempts.window_start) >= window {
            attempts.window_start = now;
            attempts.failures = 0;
        }
        attempts.failures += 1;
        if attempts.failures < self.limit {
            return None;
        }
        // Each pause is twice as long as the one before.
        let pause = window
            .saturating_mul(1 << attempts.strikes.min(10))
            .min(LONGEST_PAUSE.max(window));
        attempts.strikes += 1;
        attempts.failures = 0;
        attempts.window_start = now;
        attempts.paused_until = Some(now + pause);
        Some(pause)
    }
}

/// Limits the answers one address gets per second, in a table that never
/// grows. Two addresses may share a slot and then share its allowance.
pub(crate) struct Answers {
    limit: u32,
    started: Instant,
    hasher: RandomState,
    /// Second since start (high half) and answers in that second (low half).
    slots: Box<[AtomicU64]>,
}

impl Answers {
    pub fn new(limit: u32) -> Self {
        Self {
            limit,
            started: Instant::now(),
            hasher: RandomState::new(),
            slots: (0..ANSWER_SLOTS).map(|_| AtomicU64::new(0)).collect(),
        }
    }

    /// Whether one more answer may go to `ip` now.
    pub fn allow(&self, ip: IpAddr) -> bool {
        if self.limit == 0 {
            return true;
        }
        // Seconds start at 1 so that an untouched slot never looks current.
        let second = self.started.elapsed().as_secs() + 1;
        let slot = &self.slots[(self.hasher.hash_one(client_group(ip)) as usize) % ANSWER_SLOTS];
        let limit = u64::from(self.limit);
        let second = second & 0xffff_ffff;
        let mut current = slot.load(Ordering::Relaxed);
        loop {
            let next = if current >> 32 != second {
                second << 32 | 1
            } else if current & 0xffff_ffff < limit {
                current + 1
            } else {
                return false;
            };
            match slot.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => return true,
                Err(actual) => current = actual,
            }
        }
    }
}

/// Everything the listeners of one server share to protect it.
pub(crate) struct Guard {
    pub nonces: Nonces,
    pub logins: Logins,
    pub answers: Answers,
}

impl Guard {
    pub fn new(limits: &Limits) -> Self {
        Self {
            nonces: Nonces::new(),
            logins: Logins::new(limits.login_failures, limits.login_window),
            answers: Answers::new(limits.answers_per_second),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn nonces_are_signed_for_one_address_and_expire() {
        let nonces = Nonces::new();
        let now = 1_800_000_000;
        let nonce = nonces.issue_at(ip("192.0.2.7"), now);
        assert!(nonce.starts_with(NONCE_PREFIX));
        assert_eq!(nonce.len(), 45);
        assert!(nonces.is_valid_at(&nonce, ip("192.0.2.7"), now));
        assert!(nonces.is_valid_at(&nonce, ip("::ffff:192.0.2.7"), now));
        assert!(nonces.is_valid_at(&nonce, ip("192.0.2.7"), now + 3599));
        // Too old, somebody else's, changed, or made up.
        assert!(!nonces.is_valid_at(&nonce, ip("192.0.2.7"), now + 3600));
        assert!(!nonces.is_valid_at(&nonce, ip("192.0.2.8"), now));
        let mut later = nonce.clone();
        later.replace_range(13..21, "ffffffff");
        assert!(!nonces.is_valid_at(&later, ip("192.0.2.7"), now));
        let mut forged = nonce.clone();
        let last = if forged.ends_with('0') { "1" } else { "0" };
        forged.replace_range(44.., last);
        assert!(!nonces.is_valid_at(&forged, ip("192.0.2.7"), now));
        for junk in [
            "",
            "obMatJos2gAAA",
            "obMatJos2gAAAzzzzzzzz",
            &nonce[1..],
            "é",
        ] {
            assert!(!nonces.is_valid_at(junk, ip("192.0.2.7"), now), "{junk}");
        }
        // Another server (or this one after a restart) signs differently.
        assert!(!Nonces::new().is_valid_at(&nonce, ip("192.0.2.7"), now));
    }

    #[test]
    fn addresses_are_grouped() {
        assert_eq!(client_group(ip("192.0.2.7")), ip("192.0.2.7"));
        assert_eq!(client_group(ip("::ffff:192.0.2.7")), ip("192.0.2.7"));
        assert_eq!(
            client_group(ip("2001:db8:1:2:3:4:5:6")),
            ip("2001:db8:1:2::")
        );
        assert_ne!(
            client_group(ip("2001:db8:1:2::1")),
            client_group(ip("2001:db8:1:3::1"))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_address_that_keeps_guessing_is_paused_longer_each_time() {
        let logins = Logins::new(3, Duration::from_secs(60));
        let guesser = ip("198.51.100.7");
        assert!(!logins.paused(guesser));
        assert_eq!(logins.failed(guesser), None);
        assert_eq!(logins.failed(guesser), None);
        assert!(!logins.paused(guesser));
        assert_eq!(logins.failed(guesser), Some(Duration::from_secs(60)));
        assert!(logins.paused(guesser));
        // Nobody else is.
        assert!(!logins.paused(ip("198.51.100.8")));
        // The same /64 is one client.
        let logins6 = Logins::new(2, Duration::from_secs(60));
        assert_eq!(logins6.failed(ip("2001:db8::1")), None);
        assert!(logins6.failed(ip("2001:db8::2")).is_some());
        assert!(logins6.paused(ip("2001:db8::3")));
        assert!(!logins6.paused(ip("2001:db8:0:1::3")));

        tokio::time::advance(Duration::from_secs(61)).await;
        assert!(!logins.paused(guesser));
        assert_eq!(logins.failed(guesser), None);
        assert_eq!(logins.failed(guesser), None);
        assert_eq!(logins.failed(guesser), Some(Duration::from_secs(120)));
        tokio::time::advance(Duration::from_secs(119)).await;
        assert!(logins.paused(guesser));
        tokio::time::advance(Duration::from_secs(2)).await;
        assert!(!logins.paused(guesser));

        // Failures spread out over time never add up.
        let slow = ip("198.51.100.9");
        for _ in 0..10 {
            assert_eq!(logins.failed(slow), None);
            tokio::time::advance(Duration::from_secs(31)).await;
        }
        // Left alone long enough, an address starts afresh.
        tokio::time::advance(FORGET_AFTER).await;
        assert_eq!(logins.failed(guesser), None);
        assert_eq!(logins.failed(guesser), None);
        assert_eq!(logins.failed(guesser), Some(Duration::from_secs(60)));

        // Off.
        let off = Logins::new(0, Duration::from_secs(60));
        for _ in 0..100 {
            assert_eq!(off.failed(guesser), None);
        }
        assert!(!off.paused(guesser));
    }

    #[tokio::test(start_paused = true)]
    async fn the_table_of_failed_logins_stays_small() {
        let logins = Logins::new(5, Duration::from_secs(60));
        for i in 0..(LOGIN_TABLE as u32 + 100) {
            logins.failed(IpAddr::V4(std::net::Ipv4Addr::from(0x0b00_0000 + i)));
        }
        assert!(logins.table().len() <= LOGIN_TABLE);
    }

    #[tokio::test(start_paused = true)]
    async fn answers_are_limited_per_second() {
        let answers = Answers::new(5);
        let a = ip("203.0.113.1");
        assert_eq!((0..20).filter(|_| answers.allow(a)).count(), 5);
        tokio::time::advance(Duration::from_secs(1)).await;
        assert_eq!((0..20).filter(|_| answers.allow(a)).count(), 5);
        let unlimited = Answers::new(0);
        assert!((0..1000).all(|_| unlimited.allow(a)));
    }
}
