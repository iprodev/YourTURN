//! TURN authentication: static long-term credentials plus optional
//! time-limited credentials derived from a shared secret ("TURN REST API",
//! compatible with coturn's `use-auth-secret`).

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::prelude::BASE64_STANDARD;
use base64::Engine as _;
use ring::hmac;

use crate::engine::auth::{
    generate_auth_key_algorithm, prepare_opaque_string, AuthError, AuthHandler, AuthKey,
};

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

    /// The password of `username`, and until when it is good.
    fn password_for(&self, username: &str) -> Result<(String, Option<SystemTime>), AuthError> {
        if let Some(password) = self.users.get(username) {
            return Ok((password.clone(), None));
        }
        let secret = self.shared_secret.as_ref().ok_or(AuthError::UnknownUser)?;
        match rest_expiry(username) {
            Some(expiry) if expiry > unix_now() => Ok((
                rest_password(username, secret),
                UNIX_EPOCH.checked_add(Duration::from_secs(expiry)),
            )),
            Some(_) => Err(AuthError::Expired),
            None => Err(AuthError::UnknownUser),
        }
    }
}

impl AuthHandler for Authenticator {
    fn password_algorithms(&self) -> Vec<u16> {
        PASSWORD_ALGORITHMS.to_vec()
    }

    fn key(&self, username: &str, realm: &str, algorithm: u16) -> Result<AuthKey, AuthError> {
        let (password, valid_until) = self.password_for(username)?;
        let key = generate_auth_key_algorithm(username, realm, &password, algorithm)
            .map_err(|_| AuthError::UnsupportedAlgorithm)?;
        Ok(AuthKey { key, valid_until })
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
    use crate::engine::auth::generate_auth_key;

    #[test]
    fn static_user_matches_legacy_key() {
        let auth = Authenticator::new([("alice".into(), "s3cret".into())], None).unwrap();
        let found = auth.key("alice", "yourturn", 1).unwrap();
        assert_eq!(found.key, generate_auth_key("alice", "yourturn", "s3cret"));
        assert_eq!(found.valid_until, None, "a password does not expire");
        assert_eq!(auth.key("bob", "yourturn", 1), Err(AuthError::UnknownUser));
        assert_eq!(
            auth.key("alice", "yourturn", 2).unwrap().key.len(),
            32,
            "SHA-256 key"
        );
        assert_eq!(
            auth.key("alice", "yourturn", 9),
            Err(AuthError::UnsupportedAlgorithm)
        );
    }

    #[test]
    fn rest_credentials_validate() {
        let secret = "my-shared-secret";
        let auth = Authenticator::new([], Some(secret.into())).unwrap();

        let (user, pass) = generate_rest_credentials(secret, Duration::from_secs(600), Some("web"));
        assert!(user.ends_with(":web"));
        let found = auth.key(&user, "r", 1).unwrap();
        assert_eq!(found.key, generate_auth_key(&user, "r", &pass));
        // The session it opens ends when the credentials do.
        let left = found
            .valid_until
            .expect("time-limited")
            .duration_since(SystemTime::now())
            .unwrap();
        assert!((590..=600).contains(&left.as_secs()), "{left:?}");

        // An absurd TTL is capped instead of wrapping around into the past.
        let before = unix_now();
        let (user, _) = generate_rest_credentials(secret, Duration::MAX, None);
        let expiry = rest_expiry(&user).unwrap();
        assert!((before..=unix_now()).contains(&(expiry - MAX_TTL.as_secs())));

        let expired = format!("{}:web", unix_now() - 10);
        assert_eq!(auth.key(&expired, "r", 1), Err(AuthError::Expired));
        assert_eq!(
            auth.key("not-a-timestamp", "r", 1),
            Err(AuthError::UnknownUser)
        );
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
