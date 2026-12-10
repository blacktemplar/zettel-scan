//! Locale packs (keywords, formats) and country QR parsers for zettel-scan.
//!
//! The built-in packs are TOML files in `packs/`, compiled into the crate; their format is
//! documented in `docs/locale-packs.md`.

use zettel_scan_core::locale::LocalePack;

pub mod qr;

/// The codes of the built-in packs.
pub const BUILTIN: &[&str] = &["at", "de"];

/// The built-in pack of `code`.
///
/// # Errors
///
/// [`LoadError::Unknown`] if there is none; [`LoadError::Invalid`] only if the built-in pack is
/// broken, which the crate's tests rule out.
pub fn builtin(code: &str) -> Result<LocalePack, LoadError> {
    let toml = match code {
        "at" => include_str!("../packs/at.toml"),
        "de" => include_str!("../packs/de.toml"),
        _ => return Err(LoadError::Unknown(code.to_owned())),
    };
    parse(toml)
}

/// The pack in `toml`, e.g. one the user supplies.
///
/// # Errors
///
/// [`LoadError::Invalid`] if it is no valid pack.
pub fn parse(toml: &str) -> Result<LocalePack, LoadError> {
    Ok(toml::from_str(toml)?)
}

/// Why a pack could not be loaded.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("there is no built-in locale pack {0:?}")]
    Unknown(String),
    #[error("invalid locale pack: {0}")]
    Invalid(#[from] toml::de::Error),
}

#[cfg(test)]
mod tests;
