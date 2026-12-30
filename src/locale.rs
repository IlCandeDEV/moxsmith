//! The selected language is a presentation preference, not cluster or plan data.
use crate::storage;
use anyhow::{Result, ensure};
use std::{cell::Cell, fs, os::unix::fs::MetadataExt, path::Path};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
    #[default]
    English,
    Italian,
}

thread_local! {
    static LANGUAGE: Cell<Language> = const { Cell::new(Language::English) };
}

pub fn current() -> Language {
    LANGUAGE.get()
}
pub fn set(language: Language) {
    LANGUAGE.set(language);
}
pub fn tr<'a>(english: &'a str, italian: &'a str) -> &'a str {
    match current() {
        Language::English => english,
        Language::Italian => italian,
    }
}

// Keep format strings at compile time so Rust checks the arguments in both languages.
macro_rules! lf {
    ($en:literal, $it:literal $(, $arg:expr)* $(,)?) => {
        match $crate::locale::current() {
            $crate::locale::Language::English => format!($en $(, $arg)*),
            $crate::locale::Language::Italian => format!($it $(, $arg)*),
        }
    };
}
pub(crate) use lf;

impl Language {
    pub fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Italian => "it",
        }
    }
    fn parse(value: &str) -> Result<Self> {
        match value.trim() {
            "en" => Ok(Self::English),
            "it" => Ok(Self::Italian),
            _ => anyhow::bail!("Invalid language preference (expected en or it)"),
        }
    }
}

pub fn load() -> Result<Language> {
    if !Path::new(storage::ETC).try_exists()? {
        return Ok(Language::default());
    }
    storage::private_dir(storage::ETC)?;
    let path = Path::new(storage::ETC).join("language");
    match fs::symlink_metadata(&path) {
        Ok(m) => ensure!(
            m.is_file() && m.uid() == 0 && m.mode() & 0o077 == 0 && m.len() <= 16,
            tr(
                "Unsafe language preference file",
                "File della lingua non sicuro"
            )
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Language::default()),
        Err(e) => return Err(e.into()),
    }
    Language::parse(&fs::read_to_string(path)?)
}

pub fn save(language: Language) -> Result<()> {
    storage::atomic(storage::ETC, "language", &format!("{}\n", language.code()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preference_and_translation() {
        assert_eq!(Language::default(), Language::English);
        assert_eq!(Language::parse("it\n").unwrap(), Language::Italian);
        assert_eq!(Language::parse("en").unwrap(), Language::English);
        assert!(Language::parse("de").is_err());
        let count = 3;
        assert_eq!(lf!("{count} packages", "{count} pacchetti"), "3 packages");
        set(Language::Italian);
        assert_eq!(tr("Settings", "Impostazioni"), "Impostazioni");
        assert_eq!(lf!("{count} packages", "{count} pacchetti"), "3 pacchetti");
        set(Language::English);
    }
}
