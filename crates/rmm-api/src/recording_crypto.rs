//! Encryption of shell recordings at rest.
//!
//! File format (`<sid>.cast.enc`): the header is the magic `RMMREC1\0`, the
//! 8-byte key id (first 8 bytes of SHA-256 of the key) and a 16-byte random
//! nonce prefix. Then come records, each a big-endian `u32` ciphertext length
//! and an XChaCha20-Poly1305 ciphertext of up to 64 KiB of asciicast text. The
//! nonce is `prefix || u64 big-endian record counter`; the associated data is
//! the session id bytes followed by a flag byte (0 = more, 1 = final). The
//! writer always ends the file with a final record, so a truncated file is
//! detected.

use std::io::{self, Read, Write};
use std::path::Path;

use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use futures_util::Stream;
use rand::TryRng;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

/// A 32-byte recording key, wiped on drop.
pub type Key = Zeroizing<[u8; 32]>;

const MAGIC: &[u8; 8] = b"RMMREC1\0";
const HEADER_LEN: usize = 8 + 8 + 16;
/// Plaintext bytes per record, at most.
const RECORD_MAX: usize = 64 * 1024;
const TAG_LEN: usize = 16;

/// First 8 bytes of SHA-256 of the key.
pub fn key_id(key: &Key) -> [u8; 8] {
    let mut id = [0u8; 8];
    id.copy_from_slice(&Sha256::digest(key.as_slice())[..8]);
    id
}

/// Why a recording cannot be read.
#[derive(Debug)]
pub enum CryptoError {
    /// The underlying reader failed.
    Io(io::Error),
    /// Not a recording file.
    BadHeader,
    /// No configured key has this id.
    UnknownKey(String),
    /// A record failed authentication (changed, reordered, or another session's).
    Auth,
    /// A record has an impossible length.
    BadRecord,
    /// The file ends before its final record.
    Truncated,
    /// Data follows the final record.
    Trailing,
}

impl std::fmt::Display for CryptoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "read failed: {e}"),
            Self::BadHeader => f.write_str("not an encrypted recording"),
            Self::UnknownKey(id) => write!(f, "no recording key with id {id} is configured"),
            Self::Auth => f.write_str("recording failed authentication"),
            Self::BadRecord => f.write_str("recording has a malformed record"),
            Self::Truncated => f.write_str("recording is incomplete (no final record)"),
            Self::Trailing => f.write_str("recording has data after its final record"),
        }
    }
}

impl std::error::Error for CryptoError {}

/// The server's recording keys: one to encrypt with, any number kept for
/// decrypting older files.
#[derive(Clone, Default)]
pub struct RecordingKeys {
    /// Key new recordings are written with.
    pub current: Option<Key>,
    /// Retired keys, accepted for decryption only.
    pub old: Vec<Key>,
}

// Never print key material.
impl std::fmt::Debug for RecordingKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecordingKeys")
            .field("current", &self.current.is_some())
            .field("old", &self.old.len())
            .finish()
    }
}

/// Read a key file: 64 hex chars, and on unix no group or other access.
pub fn load_key(path: &Path) -> Result<Key, String> {
    let shown = path.display();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path)
            .map_err(|e| format!("cannot read recording key file {shown}: {e}"))?
            .permissions()
            .mode();
        if mode & 0o077 != 0 {
            return Err(format!(
                "recording key file {shown} must be mode 0600, found {:o}",
                mode & 0o777
            ));
        }
    }
    let text = Zeroizing::new(
        std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read recording key file {shown}: {e}"))?,
    );
    let raw = Zeroizing::new(
        data_encoding::HEXLOWER_PERMISSIVE
            .decode(text.trim().as_bytes())
            .map_err(|e| format!("recording key file {shown} is not hex: {e}"))?,
    );
    let key = <[u8; 32]>::try_from(raw.as_slice())
        .map_err(|_| format!("recording key file {shown} must hold exactly 32 bytes"))?;
    Ok(Zeroizing::new(key))
}

impl RecordingKeys {
    /// Load `RMM_RECORDING_KEY_FILE` and `RMM_RECORDING_OLD_KEY_FILES`
    /// (comma separated). Unset means no key; an unusable file is an error.
    pub fn from_env() -> Result<Self, String> {
        let current = match std::env::var("RMM_RECORDING_KEY_FILE") {
            Ok(p) if !p.trim().is_empty() => Some(load_key(Path::new(p.trim()))?),
            _ => None,
        };
        let old = std::env::var("RMM_RECORDING_OLD_KEY_FILES")
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(|p| load_key(Path::new(p)))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self { current, old })
    }

    fn find(&self, id: &[u8; 8]) -> Option<&Key> {
        self.current
            .iter()
            .chain(&self.old)
            .find(|k| &key_id(k) == id)
    }
}

fn cipher(key: &Key) -> io::Result<XChaCha20Poly1305> {
    XChaCha20Poly1305::new_from_slice(key.as_slice()).map_err(io::Error::other)
}

fn nonce(prefix: &[u8; 16], counter: u64) -> XNonce {
    let mut n = [0u8; 24];
    n[..16].copy_from_slice(prefix);
    n[16..].copy_from_slice(&counter.to_be_bytes());
    XNonce::from(n)
}

fn aad(sid: &[u8], flag: u8) -> Vec<u8> {
    let mut a = sid.to_vec();
    a.push(flag);
    a
}

/// Writer of an encrypted recording. Each `write` becomes records at once, so
/// a crash loses at most the last event.
pub struct EncWriter<W: Write> {
    out: W,
    cipher: XChaCha20Poly1305,
    prefix: [u8; 16],
    counter: u64,
    sid: Vec<u8>,
    hasher: Sha256,
    bytes: u64,
}

impl<W: Write> std::fmt::Debug for EncWriter<W> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EncWriter")
            .field("records", &self.counter)
            .field("bytes", &self.bytes)
            .finish_non_exhaustive()
    }
}

impl<W: Write> EncWriter<W> {
    /// Write the header to `out`.
    pub fn new(out: W, key: &Key, sid: &str) -> io::Result<Self> {
        let mut prefix = [0u8; 16];
        rand::rngs::SysRng
            .try_fill_bytes(&mut prefix)
            .map_err(io::Error::other)?;
        let mut w = Self {
            out,
            cipher: cipher(key)?,
            prefix,
            counter: 0,
            sid: sid.as_bytes().to_vec(),
            hasher: Sha256::new(),
            bytes: 0,
        };
        let mut header = Vec::with_capacity(HEADER_LEN);
        header.extend_from_slice(MAGIC);
        header.extend_from_slice(&key_id(key));
        header.extend_from_slice(&prefix);
        w.put(&header)?;
        Ok(w)
    }

    fn put(&mut self, buf: &[u8]) -> io::Result<()> {
        self.out.write_all(buf)?;
        self.hasher.update(buf);
        self.bytes += buf.len() as u64;
        Ok(())
    }

    fn record(&mut self, plain: &[u8], flag: u8) -> io::Result<()> {
        let ct = self
            .cipher
            .encrypt(
                &nonce(&self.prefix, self.counter),
                Payload {
                    msg: plain,
                    aad: &aad(&self.sid, flag),
                },
            )
            .map_err(|_| io::Error::other("recording encryption failed"))?;
        self.counter += 1;
        let len = u32::try_from(ct.len()).map_err(io::Error::other)?;
        let mut buf = Vec::with_capacity(4 + ct.len());
        buf.extend_from_slice(&len.to_be_bytes());
        buf.extend_from_slice(&ct);
        self.put(&buf)
    }

    /// Encrypt and append `data`.
    pub fn write(&mut self, data: &[u8]) -> io::Result<()> {
        data.chunks(RECORD_MAX)
            .try_for_each(|chunk| self.record(chunk, 0))
    }

    /// Write the final record; returns the SHA-256 and size of the file.
    pub fn finish(mut self) -> io::Result<([u8; 32], u64)> {
        self.record(&[], 1)?;
        self.out.flush()?;
        Ok((self.hasher.finalize().into(), self.bytes))
    }
}

struct Decrypt<R> {
    reader: R,
    keys: RecordingKeys,
    sid: Vec<u8>,
    state: Option<(XChaCha20Poly1305, [u8; 16])>,
    counter: u64,
    finished: bool,
}

fn read_exact<R: Read>(r: &mut R, buf: &mut [u8]) -> Result<(), CryptoError> {
    r.read_exact(buf).map_err(|e| match e.kind() {
        io::ErrorKind::UnexpectedEof => CryptoError::Truncated,
        _ => CryptoError::Io(e),
    })
}

impl<R: Read> Decrypt<R> {
    fn header(&mut self) -> Result<(XChaCha20Poly1305, [u8; 16]), CryptoError> {
        let mut h = [0u8; HEADER_LEN];
        read_exact(&mut self.reader, &mut h).map_err(|e| match e {
            CryptoError::Truncated => CryptoError::BadHeader,
            other => other,
        })?;
        if &h[..8] != MAGIC {
            return Err(CryptoError::BadHeader);
        }
        let id: [u8; 8] = h[8..16].try_into().map_err(|_| CryptoError::BadHeader)?;
        let prefix: [u8; 16] = h[16..].try_into().map_err(|_| CryptoError::BadHeader)?;
        let key = self
            .keys
            .find(&id)
            .ok_or_else(|| CryptoError::UnknownKey(data_encoding::HEXLOWER.encode(&id)))?;
        Ok((cipher(key).map_err(CryptoError::Io)?, prefix))
    }

    fn step(&mut self) -> Result<Option<Vec<u8>>, CryptoError> {
        if self.finished {
            return Ok(None);
        }
        if self.state.is_none() {
            self.state = Some(self.header()?);
        }
        let Some((cipher, prefix)) = &self.state else {
            return Err(CryptoError::BadHeader);
        };
        let mut len = [0u8; 4];
        read_exact(&mut self.reader, &mut len)?;
        let len = u32::from_be_bytes(len) as usize;
        if !(TAG_LEN..=RECORD_MAX + TAG_LEN).contains(&len) {
            return Err(CryptoError::BadRecord);
        }
        let mut ct = vec![0u8; len];
        read_exact(&mut self.reader, &mut ct)?;
        let n = nonce(prefix, self.counter);
        self.counter += 1;
        for flag in [0u8, 1] {
            let payload = Payload {
                msg: &ct,
                aad: &aad(&self.sid, flag),
            };
            if let Ok(plain) = cipher.decrypt(&n, payload) {
                if flag == 1 {
                    let mut extra = [0u8; 1];
                    match self.reader.read(&mut extra) {
                        Ok(0) => {}
                        Ok(_) => return Err(CryptoError::Trailing),
                        Err(e) => return Err(CryptoError::Io(e)),
                    }
                    self.finished = true;
                }
                return Ok(Some(plain));
            }
        }
        Err(CryptoError::Auth)
    }
}

impl<R: Read> Iterator for Decrypt<R> {
    type Item = Result<Vec<u8>, CryptoError>;

    fn next(&mut self) -> Option<Self::Item> {
        match self.step() {
            Ok(chunk) => chunk.map(Ok),
            Err(e) => {
                // Stop after the first error.
                self.finished = true;
                Some(Err(e))
            }
        }
    }
}

/// Decrypt a recording of session `sid`, one record at a time. The stream
/// yields an error (and then ends) for a changed, reordered, foreign or
/// truncated file; the final record is yielded as an empty chunk.
pub fn decrypt_stream<R: Read>(
    reader: R,
    keys: &RecordingKeys,
    sid: &str,
) -> impl Stream<Item = Result<Vec<u8>, CryptoError>> {
    futures_util::stream::iter(Decrypt {
        reader,
        keys: keys.clone(),
        sid: sid.as_bytes().to_vec(),
        state: None,
        counter: 0,
        finished: false,
    })
}
