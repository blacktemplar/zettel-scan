//! Locale packs (keywords, formats) and country QR parsers for zettel-scan.
//!
//! The built-in packs are TOML files in `packs/`, compiled into the crate; their format is
//! documented in `docs/locale-packs.md`.

use zettel_scan_core::locale::{Locale, LocalePack, LocaleSet};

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

/// The built-in locales of `codes`, with their QR parsers, in the order given.
///
/// # Errors
///
/// [`LoadError::NoLocales`] if `codes` is empty; [`LoadError::Unknown`] if a code has no built-in
/// pack.
pub fn builtin_set(codes: &[impl AsRef<str>]) -> Result<LocaleSet, LoadError> {
    let locales = codes
        .iter()
        .map(|code| {
            let code = code.as_ref();
            let qr = qr::parser(code).map(|parser| Box::new(parser) as _);
            Ok(Locale::new(builtin(code)?, qr))
        })
        .collect::<Result<_, LoadError>>()?;
    LocaleSet::new(locales).ok_or(LoadError::NoLocales)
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
    #[error("no locale pack is given")]
    NoLocales,
    #[error("invalid locale pack: {0}")]
    Invalid(#[from] toml::de::Error),
}

#[cfg(test)]
mod tests;
