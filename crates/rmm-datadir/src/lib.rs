//! Who owns and can reach the agent's data folder (`%ProgramData%\RMM`).
//!
//! Any signed-in user may create folders in `%ProgramData%`, and whoever
//! creates one owns it. The agent runs programs from its data folder as
//! SYSTEM, so the folder must belong to Administrators, admit only SYSTEM and
//! Administrators, and hold nothing that another account put there.
//!
//! * [`prepare`] runs in the installer, before it writes anything.
//! * [`secure`] runs at every watchdog start.
//! * [`relock`] runs at agent start, for PCs whose watchdog predates this.
//!
//! Nothing is deleted: what cannot be trusted moves to a locked folder next to
//! the data folder, named `RMM-untrusted-<time>`.
//!
//! The installer runs [`prepare`] through the program `rmm-secure-root`.
//!
//! Windows only; the crate is empty elsewhere.

#[cfg(windows)]
mod acl;
#[cfg(windows)]
mod folder;
#[cfg(windows)]
mod mark;

#[cfg(windows)]
pub use folder::{Report, prepare, relock, secure, undo_prepare};
