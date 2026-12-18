//! HMAC-signed keyset cursors. A cursor carries the `(updated_at, id)` of the
//! last row of a page and is bound to the filter set it was issued for. The
//! key lives in process memory, so cursors do not survive a restart or cross
//! instances (a client then restarts its listing).
//! shortcut: per-process key, upgrade to a shared key when the API runs
//! behind several replicas.

use std::sync::OnceLock;

use data_encoding::BASE64URL_NOPAD;
use hmac::{Hmac, KeyInit, Mac};
use rand::TryRng;
use sha2::Sha256;
use sqlx::types::Uuid;
use sqlx::types::chrono::{DateTime, Utc};

use crate::ApiError;

const PAYLOAD: usize = 8 + 16;
const TAG: usize = 32;

static KEY: OnceLock<[u8; 32]> = OnceLock::new();

fn key() -> &'static [u8; 32] {
    KEY.get_or_init(|| {
        let mut k = [0u8; 32];
        // Without randomness a predictable key would make cursors forgeable.
        #[allow(clippy::expect_used)]
        rand::rngs::SysRng
            .try_fill_bytes(&mut k)
            .expect("system randomness unavailable");
        k
    })
}

fn mac(payload: &[u8], filter_tag: &[u8]) -> Hmac<Sha256> {
    // HMAC accepts any key length, so this cannot fail.
    #[allow(clippy::expect_used)]
    let mut m = Hmac::<Sha256>::new_from_slice(key()).expect("hmac key");
    m.update(payload);
    m.update(filter_tag);
    m
}

fn bad() -> ApiError {
    ApiError::BadRequest("invalid cursor".into())
}

/// HMAC-SHA256 over `parts`, each prefixed with its u32 big-endian length.
pub fn sign_token(parts: &[&[u8]]) -> [u8; 32] {
    token_mac(parts).finalize().into_bytes().into()
}

/// Constant-time check of a [`sign_token`] tag.
pub fn verify_token(parts: &[&[u8]], tag: &[u8]) -> bool {
    token_mac(parts).verify_slice(tag).is_ok()
}

fn token_mac(parts: &[&[u8]]) -> Hmac<Sha256> {
    // HMAC accepts any key length, so this cannot fail.
    #[allow(clippy::expect_used)]
    let mut m = Hmac::<Sha256>::new_from_slice(key()).expect("hmac key");
    for p in parts {
        // Parts are small; saturate rather than panic on absurd lengths.
        m.update(&u32::try_from(p.len()).unwrap_or(u32::MAX).to_be_bytes());
        m.update(p);
    }
    m
}

/// Encode the position after the row `(updated_at, id)` under `filter_tag`.
pub fn encode(updated_at: DateTime<Utc>, id: Uuid, filter_tag: &[u8]) -> String {
    encode_seq(updated_at.timestamp_micros(), id, filter_tag)
}

/// Encode the position after the row `(seq, id)` under `filter_tag`.
pub fn encode_seq(seq: i64, id: Uuid, filter_tag: &[u8]) -> String {
    let mut buf = Vec::with_capacity(PAYLOAD + TAG);
    buf.extend_from_slice(&seq.to_be_bytes());
    buf.extend_from_slice(id.as_bytes());
    let tag = mac(&buf, filter_tag).finalize().into_bytes();
    buf.extend_from_slice(&tag);
    BASE64URL_NOPAD.encode(&buf)
}

/// Verify and decode a cursor issued for the same `filter_tag`.
pub fn decode(s: &str, filter_tag: &[u8]) -> Result<(DateTime<Utc>, Uuid), ApiError> {
    let (micros, id) = decode_seq(s, filter_tag)?;
    let ts = DateTime::from_timestamp_micros(micros).ok_or_else(bad)?;
    Ok((ts, id))
}

/// Verify and decode a cursor issued by [`encode_seq`] for the same `filter_tag`.
pub fn decode_seq(s: &str, filter_tag: &[u8]) -> Result<(i64, Uuid), ApiError> {
    let raw = BASE64URL_NOPAD.decode(s.as_bytes()).map_err(|_| bad())?;
    if raw.len() != PAYLOAD + TAG {
        return Err(bad());
    }
    let (payload, tag) = raw.split_at(PAYLOAD);
    mac(payload, filter_tag)
        .verify_slice(tag)
        .map_err(|_| bad())?;
    let micros = i64::from_be_bytes(payload[..8].try_into().map_err(|_| bad())?);
    let id = Uuid::from_slice(&payload[8..]).map_err(|_| bad())?;
    Ok((micros, id))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn sample() -> (DateTime<Utc>, Uuid) {
        (
            DateTime::from_timestamp_micros(1_700_000_123_456_789).unwrap(),
            Uuid::from_u128(0x1234_5678_9abc_def0_1234_5678_9abc_def0),
        )
    }

    #[test]
    fn round_trip_keeps_microseconds() {
        let (t, id) = sample();
        let c = encode(t, id, b"f");
        assert_eq!(decode(&c, b"f").unwrap(), (t, id));
    }

    #[test]
    fn seq_round_trip() {
        let (_, id) = sample();
        assert_eq!(
            decode_seq(&encode_seq(812, id, b"f"), b"f").unwrap(),
            (812, id)
        );
    }

    #[test]
    fn tampered_byte_is_rejected() {
        let (t, id) = sample();
        let mut raw = BASE64URL_NOPAD
            .decode(encode(t, id, b"f").as_bytes())
            .unwrap();
        raw[3] ^= 1;
        assert!(decode(&BASE64URL_NOPAD.encode(&raw), b"f").is_err());
    }

    #[test]
    fn other_filter_is_rejected() {
        let (t, id) = sample();
        assert!(decode(&encode(t, id, b"a"), b"b").is_err());
    }

    #[test]
    fn token_binds_part_boundaries() {
        let t = sign_token(&[b"ab", b"c"]);
        assert!(verify_token(&[b"ab", b"c"], &t));
        assert!(!verify_token(&[b"a", b"bc"], &t));
    }

    #[test]
    fn garbage_is_rejected() {
        for s in ["", "!!", "AAAA", &BASE64URL_NOPAD.encode(&[0u8; 56])] {
            assert!(decode(s, b"f").is_err(), "{s}");
        }
    }
}
