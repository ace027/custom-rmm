//! Security settings of a Windows device, as the agent reads them.
//!
//! Every setting is a [`Check`]: a value, or the reason it could not be read.
//! "Could not be read" is never sent as "off", so a console can tell the two
//! apart. The agent only reads; it changes none of these settings.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::canonical;

/// Subject kind for security settings (JetStream).
pub const KIND_SECURITY: &str = "sec";
/// Most administrators listed.
pub const MAX_MEMBERS: usize = 100;
/// Most antivirus or firewall products listed.
pub const MAX_PRODUCTS: usize = 20;
/// Longest name in characters.
pub const MAX_NAME: usize = 256;
/// Longest reason in characters.
pub const MAX_ERROR: usize = 300;

/// `s` without control characters and at most `max` characters long.
pub fn tidy(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(max).collect()
}

pub(crate) fn is_tidy(s: &str, max: usize) -> bool {
    !s.chars().any(char::is_control) && s.chars().count() <= max
}

/// A setting that was read, or why it was not. Exactly one is set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check<T> {
    /// What was read.
    pub value: Option<T>,
    /// Why nothing was read.
    pub error: Option<String>,
}

impl<T> Check<T> {
    pub(crate) fn valid(&self) -> bool {
        match (&self.value, &self.error) {
            (Some(_), None) => true,
            (None, Some(e)) => !e.is_empty() && is_tidy(e, MAX_ERROR),
            _ => false,
        }
    }
}

impl<T> From<Result<T, String>> for Check<T> {
    fn from(r: Result<T, String>) -> Self {
        match r {
            Ok(v) => Self {
                value: Some(v),
                error: None,
            },
            Err(e) => {
                let e = tidy(&e, MAX_ERROR);
                Self {
                    value: None,
                    error: Some(if e.is_empty() { "unknown".into() } else { e }),
                }
            }
        }
    }
}

/// How far a drive is encrypted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EncryptionState {
    /// Not encrypted.
    Decrypted,
    /// Fully encrypted.
    Encrypted,
    /// Being encrypted, or paused while doing so.
    Encrypting,
    /// Being decrypted, or paused while doing so.
    Decrypting,
}

/// BitLocker on the Windows drive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Encryption {
    /// The drive is encrypted and its key is protected. False on an encrypted
    /// drive means that protection is suspended.
    pub protected: bool,
    /// How far the drive is encrypted, if Windows says.
    pub state: Option<EncryptionState>,
}

/// The security chip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tpm {
    /// Windows can use a TPM.
    pub present: bool,
    /// `1.2` or `2.0`.
    pub version: Option<String>,
}

/// An antivirus or firewall product.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Product {
    /// Product name.
    pub name: String,
    /// It is on and protecting the device.
    pub enabled: bool,
    /// Its definitions are current, if the source says.
    pub up_to_date: Option<bool>,
    /// Days since its definitions changed, if the source says.
    pub definitions_age_days: Option<u32>,
}

/// Where the antivirus list comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AntivirusSource {
    /// Windows Security Center, which knows every registered product.
    SecurityCenter,
    /// Microsoft Defender itself. Windows Server has no Security Center, so
    /// another product may protect the device unseen.
    Defender,
}

/// Antivirus products.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Antivirus {
    /// Who listed them.
    pub source: AntivirusSource,
    /// The products; empty means that there is none.
    pub products: Vec<Product>,
}

/// Windows Firewall per network type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Firewall {
    /// On for domain networks.
    pub domain: bool,
    /// On for private networks.
    pub private: bool,
    /// On for public networks.
    pub public: bool,
    /// Other firewalls Windows Security Center knows; `None` when it could not
    /// be asked, as on Windows Server.
    pub other_products: Option<Vec<Product>>,
}

/// What an administrators entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemberKind {
    /// One account.
    User,
    /// A group; its members are administrators too and are not listed.
    Group,
    /// Anything else, such as a deleted account.
    Other,
}

/// One entry of the local Administrators group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Member {
    /// Security identifier.
    pub sid: String,
    /// `DOMAIN\name`, if it could be looked up.
    pub name: Option<String>,
    /// Kind of entry.
    pub kind: MemberKind,
    /// Whether the account is disabled; known for local accounts only.
    pub disabled: Option<bool>,
}

/// The local Administrators group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Administrators {
    /// Direct members, ordered by identifier.
    pub members: Vec<Member>,
    /// There are more than are listed.
    pub truncated: bool,
}

/// Remote Desktop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteDesktop {
    /// Connections are allowed.
    pub enabled: bool,
    /// Sign-in is required before a session starts (NLA), if Windows says.
    pub nla_required: Option<bool>,
}

/// Every setting that is read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecurityChecks {
    /// Encryption of the Windows drive.
    pub encryption: Check<Encryption>,
    /// Security chip.
    pub tpm: Check<Tpm>,
    /// Secure Boot is on.
    pub secure_boot: Check<bool>,
    /// Antivirus.
    pub antivirus: Check<Antivirus>,
    /// Firewall.
    pub firewall: Check<Firewall>,
    /// Local administrators.
    pub administrators: Check<Administrators>,
    /// Remote Desktop.
    pub remote_desktop: Check<RemoteDesktop>,
    /// The file server accepts SMB 1.
    pub smb1: Check<bool>,
    /// User Account Control is on.
    pub uac: Check<bool>,
}

impl SecurityChecks {
    /// SHA-256 of the canonical encoding; changes only when a setting does.
    pub fn hash(&self) -> [u8; 32] {
        // No floats, so encoding cannot fail; an empty input still hashes.
        Sha256::digest(canonical::to_canonical_vec(self).unwrap_or_default()).into()
    }

    /// Check sizes and text, naming the first setting that breaks a rule.
    pub fn check(&self) -> Result<(), &'static str> {
        let products = |list: &[Product]| {
            list.len() <= MAX_PRODUCTS && list.iter().all(|p| is_tidy(&p.name, MAX_NAME))
        };
        let encryption = self.encryption.valid();
        let tpm = self.tpm.valid()
            && self
                .tpm
                .value
                .as_ref()
                .is_none_or(|t| t.version.as_deref().is_none_or(|v| is_tidy(v, 8)));
        let antivirus = self.antivirus.valid()
            && self
                .antivirus
                .value
                .as_ref()
                .is_none_or(|a| products(&a.products));
        let firewall = self.firewall.valid()
            && self
                .firewall
                .value
                .as_ref()
                .is_none_or(|f| f.other_products.as_deref().is_none_or(products));
        let administrators = self.administrators.valid()
            && self.administrators.value.as_ref().is_none_or(|a| {
                a.members.len() <= MAX_MEMBERS
                    && a.members.iter().all(|m| {
                        is_tidy(&m.sid, MAX_NAME)
                            && m.name.as_deref().is_none_or(|n| is_tidy(n, MAX_NAME))
                    })
            });
        for (ok, name) in [
            (encryption, "encryption"),
            (tpm, "tpm"),
            (self.secure_boot.valid(), "secure_boot"),
            (antivirus, "antivirus"),
            (firewall, "firewall"),
            (administrators, "administrators"),
            (self.remote_desktop.valid(), "remote_desktop"),
            (self.smb1.valid(), "smb1"),
            (self.uac.valid(), "uac"),
        ] {
            if !ok {
                return Err(name);
            }
        }
        Ok(())
    }
}

/// The security settings of a device at one moment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecurityReport {
    /// Schema version.
    pub v: u8,
    /// UUIDv7 message id.
    pub msg_id: Uuid,
    /// When the settings were read, unix milliseconds.
    pub sent_at: i64,
    /// The settings.
    pub checks: SecurityChecks,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telemetry::{SCHEMA_VERSION, decode, encode};

    fn checks() -> SecurityChecks {
        SecurityChecks {
            encryption: Ok(Encryption {
                protected: true,
                state: Some(EncryptionState::Encrypted),
            })
            .into(),
            tpm: Ok(Tpm {
                present: true,
                version: Some("2.0".into()),
            })
            .into(),
            secure_boot: Ok(true).into(),
            antivirus: Ok(Antivirus {
                source: AntivirusSource::SecurityCenter,
                products: vec![Product {
                    name: "Windows Defender".into(),
                    enabled: true,
                    up_to_date: Some(true),
                    definitions_age_days: None,
                }],
            })
            .into(),
            firewall: Err("service starting".into()).into(),
            administrators: Ok(Administrators {
                members: vec![Member {
                    sid: "S-1-5-21-1-2-3-500".into(),
                    name: Some("PC\\Administrator".into()),
                    kind: MemberKind::User,
                    disabled: Some(true),
                }],
                truncated: false,
            })
            .into(),
            remote_desktop: Ok(RemoteDesktop {
                enabled: false,
                nla_required: None,
            })
            .into(),
            smb1: Ok(false).into(),
            uac: Ok(true).into(),
        }
    }

    #[test]
    fn round_trips_and_passes_its_own_check() {
        let r = SecurityReport {
            v: SCHEMA_VERSION,
            msg_id: Uuid::now_v7(),
            sent_at: 5,
            checks: checks(),
        };
        assert_eq!(
            decode::<SecurityReport>(&encode(&r).expect("enc")).expect("dec"),
            r
        );
        assert_eq!(r.checks.check(), Ok(()));
    }

    #[test]
    fn hash_follows_the_settings() {
        let a = checks();
        let mut b = a.clone();
        assert_eq!(a.hash(), b.hash());
        b.smb1 = Err("cannot ask".into()).into();
        assert_ne!(a.hash(), b.hash());
    }

    #[test]
    fn a_failed_check_never_carries_a_value() {
        let mut c = checks();
        c.uac.error = Some("why".into());
        assert_eq!(c.check(), Err("uac"));
        c.uac = Check {
            value: None,
            error: None,
        };
        assert_eq!(c.check(), Err("uac"));
    }

    #[test]
    fn reasons_are_cleaned_and_oversized_lists_refused() {
        let e: Check<bool> = Err(format!("bad\0\r\n{}", "x".repeat(900))).into();
        assert!(e.valid());
        let empty: Check<bool> = Err("\n".into()).into();
        assert!(empty.valid());

        let mut c = checks();
        let one = c.administrators.value.as_ref().expect("value").members[0].clone();
        c.administrators = Ok(Administrators {
            members: vec![one; MAX_MEMBERS + 1],
            truncated: true,
        })
        .into();
        assert_eq!(c.check(), Err("administrators"));

        let mut c = checks();
        if let Some(a) = c.antivirus.value.as_mut() {
            a.products[0].name = "nul\0".into();
        }
        assert_eq!(c.check(), Err("antivirus"));
    }
}
