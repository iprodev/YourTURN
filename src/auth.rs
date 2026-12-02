//! TURN authentication: static long-term credentials plus optional
//! time-limited credentials derived from a shared secret ("TURN REST API",
//! compatible with coturn's `use-auth-secret`).

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::prelude::BASE64_STANDARD;
use base64::Engine as _;
use ring::hmac;
use turn::auth::{generate_auth_key_algorithm, prepare_opaque_string, AuthHandler};
use turn::Error;

use crate::logging::{printable, Throttle};

/// RFC 8489 password algorithms, in order of preference: SHA-256, then MD5.
/// Browsers only speak the legacy MD5 scheme, which is what they get when
/// they do not negotiate.
const PASSWORD_ALGORITHMS: [u16; 2] = [2, 1];

/// Authenticates TURN users.
pub struct Authenticator {
    users: BTreeMap<String, String>,
    shared_secret: Option<String>,
}

impl Authenticator {
    /// `users` are `(username, password)` pairs; `shared_secret` enables
    /// time-limited credentials.
    pub fn new(
        users: impl IntoIterator<Item = (String, String)>,
        shared_secret: Option<String>,
    ) -> anyhow::Result<Self> {
        let mut map = BTreeMap::new();
        for (username, password) in users {
            let username = prepare_opaque_string(&username)
                .map_err(|e| anyhow::anyhow!("invalid username: {e}"))?;
            let password = prepare_opaque_string(&password)
                .map_err(|e| anyhow::anyhow!("invalid password: {e}"))?;
            map.insert(username, password);
        }
        Ok(Self {
            users: map,
            shared_secret,
        })
    }

    fn password_for(&self, username: &str, src_addr: SocketAddr) -> Result<String, Error> {
        if let Some(password) = self.users.get(username) {
            return Ok(password.clone());
        }
        if let Some(secret) = &self.shared_secret {
            return match rest_expiry(username) {
                Some(expiry) if expiry > unix_now() => Ok(rest_password(username, secret)),
                Some(_) => {
                    rejected("expired credentials", username, src_addr);
                    Err(Error::Other("expired credentials".into()))
                }
                None => {
                    rejected("unknown user", username, src_addr);
                    Err(Error::Other("unknown user".into()))
                }
            };
        }
        rejected("unknown user", username, src_addr);
        Err(Error::Other("unknown user".into()))
    }
}

/// Logs a rejected login. The name is whatever the client sent, so it is
/// escaped, and a client that keeps trying can't fill the log.
fn rejected(what: &str, username: &str, src_addr: SocketAddr) {
    static REJECTED: Throttle = Throttle::new(5, Duration::from_secs(60));
    if let Some(more) = REJECTED.check() {
        log::warn!(
            "Rejected {what} \"{}\" from {src_addr}{}",
            printable(username),
            if more > 0 {
                format!(" ({more} more rejected logins not shown)")
            } else {
                String::new()
            }
        );
    }
}

impl AuthHandler for Authenticator {
    fn password_algorithms(&self) -> Vec<u16> {
        PASSWORD_ALGORITHMS.to_vec()
    }

    fn auth_handle_algorithm(
        &self,
        username: &str,
        realm: &str,
        src_addr: SocketAddr,
        algorithm: u16,
    ) -> Result<Vec<u8>, Error> {
        let password = self.password_for(username, src_addr)?;
        generate_auth_key_algorithm(username, realm, &password, algorithm)
    }

    fn auth_handle(
        &self,
        username: &str,
        realm: &str,
        src_addr: SocketAddr,
    ) -> Result<Vec<u8>, Error> {
        self.auth_handle_algorithm(username, realm, src_addr, 1)
    }
}

/// Longest lifetime for time-limited credentials (10 years).
pub const MAX_TTL: Duration = Duration::from_secs(3650 * 86_400);

/// Time-limited credentials: `username = "<unix-expiry>[:<user-id>]"`,
/// `password = base64(HMAC-SHA1(secret, username))`. `ttl` is capped at
/// [`MAX_TTL`].
pub fn generate_rest_credentials(
    shared_secret: &str,
    ttl: Duration,
    user_id: Option<&str>,
) -> (String, String) {
    let expiry = unix_now().saturating_add(ttl.min(MAX_TTL).as_secs());
    let username = match user_id.map(str::trim).filter(|u| !u.is_empty()) {
        Some(id) => format!("{expiry}:{id}"),
        None => expiry.to_string(),
    };
    let password = rest_password(&username, shared_secret);
    (username, password)
}

/// `base64(HMAC-SHA1(secret, username))`.
pub fn rest_password(username: &str, shared_secret: &str) -> String {
    let key = hmac::Key::new(
        hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
        shared_secret.as_bytes(),
    );
    BASE64_STANDARD.encode(hmac::sign(&key, username.as_bytes()).as_ref())
}

/// Extracts the expiry timestamp from a REST-style username.
fn rest_expiry(username: &str) -> Option<u64> {
    username.split(':').next()?.parse().ok()
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use turn::auth::generate_auth_key;

    fn addr() -> SocketAddr {
        "127.0.0.1:5000".parse().unwrap()
    }

    #[test]
    fn static_user_matches_legacy_key() {
        let auth = Authenticator::new([("alice".into(), "s3cret".into())], None).unwrap();
        let key = auth.auth_handle("alice", "yourturn", addr()).unwrap();
        assert_eq!(key, generate_auth_key("alice", "yourturn", "s3cret"));
        assert!(auth.auth_handle("bob", "yourturn", addr()).is_err());
        assert_eq!(
            auth.auth_handle_algorithm("alice", "yourturn", addr(), 2)
                .unwrap()
                .len(),
            32,
            "SHA-256 key"
        );
    }

    #[test]
    fn rest_credentials_validate() {
        let secret = "my-shared-secret";
        let auth = Authenticator::new([], Some(secret.into())).unwrap();

        let (user, pass) = generate_rest_credentials(secret, Duration::from_secs(600), Some("web"));
        assert!(user.ends_with(":web"));
        let key = auth.auth_handle(&user, "r", addr()).unwrap();
        assert_eq!(key, generate_auth_key(&user, "r", &pass));

        // An absurd TTL is capped instead of wrapping around into the past.
        let before = unix_now();
        let (user, _) = generate_rest_credentials(secret, Duration::MAX, None);
        let expiry = rest_expiry(&user).unwrap();
        assert!((before..=unix_now()).contains(&(expiry - MAX_TTL.as_secs())));

        let expired = format!("{}:web", unix_now() - 10);
        assert!(auth.auth_handle(&expired, "r", addr()).is_err());
        assert!(auth.auth_handle("not-a-timestamp", "r", addr()).is_err());
    }

    #[test]
    fn rest_password_known_vector() {
        // coturn-compatible: base64(HMAC-SHA1("secret", "1700000000:user"))
        assert_eq!(
            rest_password("1700000000:user", "secret"),
            "I/MZeIG6MwzOV8Uubr9liB2556o="
        );
    }
}
