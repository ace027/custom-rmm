//! Programs installed on a Windows device: name, version and publisher.
//!
//! Nothing else about a program or its user is ever sent. A list that could
//! not be read carries the reason, so it is never taken for an empty one.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::canonical;
use crate::security::{Check, is_tidy, tidy};

/// Subject kind for installed programs (JetStream).
pub const KIND_SOFTWARE: &str = "soft";
/// Most programs listed.
pub const MAX_PROGRAMS: usize = 1000;
/// Longest program name in characters.
pub const MAX_NAME: usize = 256;
/// Longest version in characters.
pub const MAX_VERSION: usize = 64;
/// Longest publisher in characters.
pub const MAX_PUBLISHER: usize = 128;
/// Most bytes of text in one list.
pub const MAX_BYTES: usize = 256 * 1024;

/// An installed program.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Program {
    /// Name as Windows shows it.
    pub name: String,
    /// Version as the program states it, if it does.
    pub version: Option<String>,
    /// Publisher as the program states it, if it does.
    pub publisher: Option<String>,
}

impl Program {
    fn bytes(&self) -> usize {
        self.name.len()
            + self.version.as_deref().map_or(0, str::len)
            + self.publisher.as_deref().map_or(0, str::len)
    }
}

/// The programs of one device, ordered and without duplicates.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgramList {
    /// The programs.
    pub programs: Vec<Program>,
    /// Some are missing: over the limits, or unreadable. The list then proves
    /// that a program is there, never that it is not.
    pub incomplete: bool,
}

impl ProgramList {
    /// Clean, order and cut what was found. `incomplete` says that some
    /// programs could not be read.
    pub fn new(found: impl IntoIterator<Item = Program>, incomplete: bool) -> Self {
        let text = |s: Option<String>, max| {
            s.map(|s| tidy(s.trim(), max))
                .filter(|s| !s.trim().is_empty())
        };
        let mut programs: Vec<Program> = found
            .into_iter()
            .filter_map(|p| {
                Some(Program {
                    name: text(Some(p.name), MAX_NAME)?,
                    version: text(p.version, MAX_VERSION),
                    publisher: text(p.publisher, MAX_PUBLISHER),
                })
            })
            .collect();
        programs.sort();
        programs.dedup();
        let mut bytes = 0;
        let fits = programs
            .iter()
            .take(MAX_PROGRAMS)
            .take_while(|p| {
                bytes += p.bytes();
                bytes <= MAX_BYTES
            })
            .count();
        let cut = fits < programs.len();
        programs.truncate(fits);
        Self {
            programs,
            incomplete: incomplete || cut,
        }
    }

    fn valid(&self) -> bool {
        let text = |s: &str, max| !s.is_empty() && is_tidy(s, max);
        self.programs.len() <= MAX_PROGRAMS
            && self.programs.iter().map(Program::bytes).sum::<usize>() <= MAX_BYTES
            && self.programs.iter().all(|p| {
                text(&p.name, MAX_NAME)
                    && p.version.as_deref().is_none_or(|v| text(v, MAX_VERSION))
                    && p.publisher
                        .as_deref()
                        .is_none_or(|v| text(v, MAX_PUBLISHER))
            })
    }
}

/// The installed programs of a device at one moment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoftwareReport {
    /// Schema version.
    pub v: u8,
    /// UUIDv7 message id.
    pub msg_id: Uuid,
    /// When the list was read, unix milliseconds.
    pub sent_at: i64,
    /// The list, or why it could not be read.
    pub list: Check<ProgramList>,
}

impl SoftwareReport {
    /// Whether the report keeps to the limits.
    pub fn is_valid(&self) -> bool {
        self.list.valid() && self.list.value.as_ref().is_none_or(ProgramList::valid)
    }
}

/// SHA-256 of the canonical encoding; changes only when the list does.
pub fn hash(list: &Check<ProgramList>) -> [u8; 32] {
    // No floats, so encoding cannot fail; an empty input still hashes.
    Sha256::digest(canonical::to_canonical_vec(list).unwrap_or_default()).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telemetry::{SCHEMA_VERSION, decode, encode};

    fn program(name: &str, version: &str) -> Program {
        Program {
            name: name.into(),
            version: Some(version.into()),
            publisher: Some("Contoso".into()),
        }
    }

    fn report(list: Check<ProgramList>) -> SoftwareReport {
        SoftwareReport {
            v: SCHEMA_VERSION,
            msg_id: Uuid::now_v7(),
            sent_at: 5,
            list,
        }
    }

    #[test]
    fn a_list_is_cleaned_ordered_and_round_trips() {
        let list = ProgramList::new(
            [
                program("Zip\0 ", "1"),
                program("App", " 2.0 "),
                program("App", "2.0"),
                program("  ", "3"),
                Program {
                    name: "Bare".into(),
                    version: Some("\n".into()),
                    publisher: None,
                },
            ],
            false,
        );
        let names: Vec<_> = list.programs.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["App", "Bare", "Zip"]);
        assert_eq!(list.programs[1].version, None);
        assert!(!list.incomplete);
        let r = report(Ok(list).into());
        assert!(r.is_valid());
        let back: SoftwareReport = decode(&encode(&r).expect("enc")).expect("dec");
        assert_eq!(back, r);
    }

    #[test]
    fn the_order_found_does_not_look_like_a_change() {
        let list = |a, b| Ok(ProgramList::new([a, b], false)).into();
        let (x, y) = (program("X", "1"), program("Y", "1"));
        let one = hash(&list(x.clone(), y.clone()));
        assert_eq!(one, hash(&list(y, x.clone())));
        assert_ne!(one, hash(&list(x, program("Y", "2"))));
        assert_ne!(one, hash(&Err("no access".to_owned()).into()));
    }

    #[test]
    fn a_cut_list_says_so_and_stays_inside_the_limits() {
        let many = |n: usize, len: usize| {
            ProgramList::new(
                (0..n).map(|i| program(&format!("{i:05}{}", "é".repeat(len)), "1")),
                false,
            )
        };
        let long = many(MAX_PROGRAMS + 1, 1);
        assert_eq!((long.programs.len(), long.incomplete), (MAX_PROGRAMS, true));
        let big = many(MAX_PROGRAMS, MAX_NAME);
        assert!(big.programs.len() < MAX_PROGRAMS && big.incomplete);
        assert!(!many(MAX_PROGRAMS, 1).incomplete);
        for list in [long, big] {
            let r = report(Ok(list).into());
            assert!(r.is_valid());
            // Far below the 1 MiB a NATS message may have.
            assert!(encode(&r).expect("enc").len() < 512 * 1024);
        }
    }

    #[test]
    fn a_report_over_the_limits_is_refused() {
        let bad = |p: Program| {
            !report(
                Ok(ProgramList {
                    programs: vec![p],
                    incomplete: false,
                })
                .into(),
            )
            .is_valid()
        };
        assert!(bad(program("", "1")));
        assert!(bad(program("nul\0", "1")));
        assert!(bad(program("App", &"9".repeat(MAX_VERSION + 1))));
        let mut both = report(Err("why".to_owned()).into());
        assert!(both.is_valid());
        both.list.value = Some(ProgramList::default());
        assert!(!both.is_valid());
    }
}
