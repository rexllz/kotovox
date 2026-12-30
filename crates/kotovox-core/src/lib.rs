//! Platform-independent core. Nothing in this crate knows about fcitx5, audio or a model format.
//!
//! ```text
//! raw keys -> spelling graph -> lattice -> beam search with a language model -> candidates
//!            (scheme)          (lexicon, Latin words, user memory)
//! ```

pub mod config;
pub mod context;
pub mod convert;
pub mod dictation;
pub mod latin;
pub mod lexicon;
pub mod lm;
pub mod measure;
pub mod memory;
pub mod review;
pub mod scheme;
pub mod session;
pub mod sound;
pub mod storage;

mod lattice;
mod line;
mod revision;
mod search;
#[cfg(test)]
mod tests;
mod topic;

pub use convert::{Candidate, Conversion, Converter, Options};

// All four consumers depend on this crate. Make Cargo recheck their
// artifacts after switching source trees or extracting an older archive
// over the same directory. The absolute path need not enter the program.
const _: Option<&str> = option_env!("KOTOVOX_BUILD_ROOT");
const _: Option<&str> = option_env!("KOTOVOX_ARCHIVE_COMMIT");

/// The longest input that is converted. More keys are kept but shown as typed.
pub const MAX_INPUT: usize = 96;

/// Error with a message for the user.
#[derive(Debug)]
pub struct Error(pub String);
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}
