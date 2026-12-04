use std::time::SystemTime;

use md5::{Digest, Md5};
use precis_profiles::{precis_core::profile::PrecisFastInvocation, OpaqueString};

use crate::engine::error::*;

/// The long-term key of a user (RFC 8489 section 9.2.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthKey {
    pub key: Vec<u8>,
    /// For time-limited credentials: when they expire. An allocation made
    /// with them ends then at the latest.
    pub valid_until: Option<SystemTime>,
}

/// Why no key is available for a user name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthError {
    UnknownUser,
    /// Time-limited credentials that are past their time.
    Expired,
    UnsupportedAlgorithm,
}

/// Knows the users.
pub trait AuthHandler: Send + Sync {
    /// Password algorithms in preference order (RFC 8489 section 18.5):
    /// 1 = MD5, 2 = SHA-256.
    fn password_algorithms(&self) -> Vec<u16> {
        vec![1]
    }

    /// The key of `username` for `algorithm`. The user name is exactly what
    /// the client sent.
    fn key(
        &self,
        username: &str,
        realm: &str,
        algorithm: u16,
    ) -> std::result::Result<AuthKey, AuthError>;
}

/// `MD5(username ":" realm ":" password)`, the legacy long-term key.
pub fn generate_auth_key(username: &str, realm: &str, password: &str) -> Vec<u8> {
    let s = format!("{username}:{realm}:{password}");

    let mut h = Md5::new();
    h.update(s.as_bytes());
    h.finalize().as_slice().to_vec()
}

/// Apply the RFC 8489 OpaqueString profile before sending credential strings.
pub fn prepare_opaque_string(value: &str) -> Result<String> {
    OpaqueString::enforce(value)
        .map(|value| value.into_owned())
        .map_err(|error| Error::Other(format!("invalid credential string: {error}")))
}

/// Prepare a REALM value with the length required by RFC 8489 section 14.9.
pub fn prepare_realm(value: &str) -> Result<String> {
    let realm = prepare_opaque_string(value)?;
    if realm.is_empty() || realm.chars().count() >= 128 {
        return Err(Error::Other("invalid realm length".into()));
    }
    Ok(realm)
}

/// Derive a checked long-term key with the registered MD5 (1) or SHA-256 (2) algorithm.
/// The username must already have been prepared for the USERNAME attribute.
pub fn generate_auth_key_algorithm(
    username: &str,
    realm: &str,
    password: &str,
    algorithm: u16,
) -> Result<Vec<u8>> {
    let value = format!(
        "{username}:{}:{}",
        prepare_opaque_string(realm)?,
        prepare_opaque_string(password)?,
    );
    match algorithm {
        1 => Ok(Md5::digest(value.as_bytes()).to_vec()),
        2 => Ok(
            ring::digest::digest(&ring::digest::SHA256, value.as_bytes())
                .as_ref()
                .to_vec(),
        ),
        _ => Err(Error::Other("unsupported password algorithm".into())),
    }
}
