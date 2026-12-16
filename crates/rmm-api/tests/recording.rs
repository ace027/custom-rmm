//! Encrypted recording format.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use futures_util::StreamExt;
use rmm_api::recording_crypto::{
    CryptoError, EncWriter, Key, RecordingKeys, decrypt_stream, key_id, load_key,
};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const SID: &str = "0a0b0c0d";

fn key(b: u8) -> Key {
    Zeroizing::new([b; 32])
}

fn keys(b: u8) -> RecordingKeys {
    RecordingKeys {
        current: Some(key(b)),
        old: Vec::new(),
    }
}

async fn open(file: &[u8], keys: &RecordingKeys, sid: &str) -> Result<Vec<u8>, CryptoError> {
    let mut out = Vec::new();
    let mut s = Box::pin(decrypt_stream(
        std::io::Cursor::new(file.to_vec()),
        keys,
        sid,
    ));
    while let Some(chunk) = s.next().await {
        out.extend_from_slice(&chunk?);
    }
    Ok(out)
}

fn write_all(k: &Key, sid: &str) -> (Vec<u8>, Vec<u8>) {
    // The writer owns its sink, so use a shared buffer through a file in memory.
    let mut buf = Vec::new();
    let mut plain = Vec::new();
    {
        let mut w = EncWriter::new(&mut buf, k, sid).unwrap();
        for part in [&b"first\n"[..], &[b'x'; 70_000][..], b"last\n"] {
            w.write(part).unwrap();
            plain.extend_from_slice(part);
        }
        w.finish().unwrap();
    }
    (buf, plain)
}

#[tokio::test]
async fn round_trip_multi_record() {
    let (file, plain) = write_all(&key(1), SID);
    assert_eq!(open(&file, &keys(1), SID).await.unwrap(), plain);
}

#[tokio::test]
async fn hash_and_size_describe_the_stored_file() {
    let mut buf = Vec::new();
    let mut w = EncWriter::new(&mut buf, &key(1), SID).unwrap();
    w.write(b"hello").unwrap();
    let (hash, bytes) = w.finish().unwrap();
    assert_eq!(bytes, buf.len() as u64);
    assert_eq!(Sha256::digest(&buf).as_slice(), hash);
}

#[tokio::test]
async fn empty_session_is_header_and_final_record() {
    let mut buf = Vec::new();
    EncWriter::new(&mut buf, &key(1), SID)
        .unwrap()
        .finish()
        .unwrap();
    assert_eq!(buf.len(), 32 + 4 + 16);
    assert!(open(&buf, &keys(1), SID).await.unwrap().is_empty());
}

#[tokio::test]
async fn flipped_ciphertext_byte_fails() {
    let (mut file, _) = write_all(&key(1), SID);
    file[40] ^= 1;
    assert!(matches!(
        open(&file, &keys(1), SID).await,
        Err(CryptoError::Auth)
    ));
}

#[tokio::test]
async fn missing_final_record_fails() {
    let mut w_buf = Vec::new();
    let mut w = EncWriter::new(&mut w_buf, &key(1), SID).unwrap();
    w.write(b"data").unwrap();
    // A crashed server: the file has the header and one record, no final one.
    drop(w);
    assert!(matches!(
        open(&w_buf, &keys(1), SID).await,
        Err(CryptoError::Truncated)
    ));
    // Cutting the final record off a finished file is caught too.
    let (file, _) = write_all(&key(1), SID);
    let cut = &file[..file.len() - (4 + 16)];
    assert!(matches!(
        open(cut, &keys(1), SID).await,
        Err(CryptoError::Truncated)
    ));
    // And so is a cut inside a record.
    let cut = &file[..file.len() - 3];
    assert!(matches!(
        open(cut, &keys(1), SID).await,
        Err(CryptoError::Truncated)
    ));
}

#[tokio::test]
async fn swapped_records_fail() {
    let mut buf = Vec::new();
    let mut w = EncWriter::new(&mut buf, &key(1), SID).unwrap();
    w.write(b"aaaa").unwrap();
    w.write(b"bbbb").unwrap();
    w.finish().unwrap();
    // Two equal-sized data records follow the 32-byte header.
    let rec = 4 + 4 + 16;
    let mut swapped = buf.clone();
    swapped[32..32 + rec].copy_from_slice(&buf[32 + rec..32 + 2 * rec]);
    swapped[32 + rec..32 + 2 * rec].copy_from_slice(&buf[32..32 + rec]);
    assert!(matches!(
        open(&swapped, &keys(1), SID).await,
        Err(CryptoError::Auth)
    ));
}

#[tokio::test]
async fn other_session_fails() {
    let (file, _) = write_all(&key(1), SID);
    assert!(matches!(
        open(&file, &keys(1), "ffff").await,
        Err(CryptoError::Auth)
    ));
}

#[tokio::test]
async fn old_key_is_selected_by_id() {
    let (file, plain) = write_all(&key(1), SID);
    let rotated = RecordingKeys {
        current: Some(key(2)),
        old: vec![key(1)],
    };
    assert_eq!(open(&file, &rotated, SID).await.unwrap(), plain);
}

#[tokio::test]
async fn unknown_key_id_is_a_clear_error() {
    let (file, _) = write_all(&key(1), SID);
    let err = open(&file, &keys(2), SID).await.unwrap_err();
    assert!(matches!(err, CryptoError::UnknownKey(_)));
    assert!(err.to_string().contains(&hex(&key_id(&key(1)))));
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(unix)]
#[test]
fn key_file_modes() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("rmm-key-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("k");
    std::fs::write(&path, format!("{}\n", "ab".repeat(32))).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(load_key(&path).unwrap_err().contains("0600"));
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(*load_key(&path).unwrap(), [0xab; 32]);
    std::fs::write(&path, "abcd").unwrap();
    assert!(load_key(&path).unwrap_err().contains("32 bytes"));
    let _ = std::fs::remove_dir_all(&dir);
}
