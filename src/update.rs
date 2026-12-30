//! Check only published releases of the repository selected at build time.
//! No cluster data is submitted and the update is never installed silently.
use crate::locale::{lf, tr};
use crate::{jobs, system};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fmt, fs,
    path::{Path, PathBuf},
    process::Command,
};

const PACKAGE: &str = "moxsmith_amd64.deb";
const MAX_PACKAGE: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Version([u32; 3]);

impl Version {
    fn parse(s: &str) -> Result<Self> {
        let parts: Vec<_> = s.split('.').collect();
        ensure!(
            parts.len() == 3,
            tr("Unsupported version", "Versione non supportata")
        );
        let mut v = [0; 3];
        for (i, part) in parts.iter().enumerate() {
            v[i] = part.parse()?;
            ensure!(
                v[i].to_string() == *part,
                tr("Invalid version", "Versione non valida")
            );
        }
        Ok(Self(v))
    }
}
impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0[0], self.0[1], self.0[2])
    }
}

fn repository() -> Result<&'static str> {
    let repo = option_env!("MOXSMITH_RELEASE_REPOSITORY").context(tr(
        "Build has no update repository configured",
        "Build senza repository di aggiornamento configurato",
    ))?;
    let parts: Vec<_> = repo.split('/').collect();
    ensure!(
        parts.len() == 2 && parts.iter().all(|p| system::safe_name(p)),
        tr("Invalid repository", "Repository non valido")
    );
    Ok(repo)
}

fn curl(url: &str, max_time: &str, max_size: &str, output: Option<&str>) -> Result<String> {
    // --disable must be the first option: do not read a user curlrc as root.
    let mut args = vec![
        "curl",
        "--disable",
        "--fail",
        "--silent",
        "--show-error",
        "--location",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--max-redirs",
        "5",
        "--connect-timeout",
        "3",
        "--max-time",
        max_time,
        "--max-filesize",
        max_size,
        "--user-agent",
        "Moxsmith",
    ];
    if let Some(path) = output {
        args.extend(["--output", path]);
    }
    args.extend(["--", url]);
    system::local(&args)
}

fn newer(current: &str, json: &str) -> Result<Option<Version>> {
    let tag = system::json(
        json,
        "die if ref($j) ne 'HASH' || $j->{draft} || $j->{prerelease}; row($j->{tag_name});",
        &[],
    )?;
    let latest = Version::parse(
        tag.trim_end()
            .strip_prefix('v')
            .context(tr("Invalid tag", "Tag non valido"))?,
    )?;
    Ok((latest > Version::parse(current)?).then_some(latest))
}

pub fn check() -> Result<Option<Version>> {
    let repo = repository()?;
    let json = curl(
        &format!("https://api.github.com/repos/{repo}/releases/latest"),
        "5",
        "1048576",
        None,
    )?;
    newer(env!("CARGO_PKG_VERSION"), &json)
}

fn expected_digest(text: &str) -> Result<&str> {
    let mut lines = text.lines();
    let line = lines
        .next()
        .context(tr("Checksum missing", "Checksum mancante"))?;
    ensure!(
        lines.next().is_none(),
        tr("Unexpected checksum manifest", "Manifest checksum inatteso")
    );
    let (hex, name) = line
        .split_once("  ")
        .context(tr("Invalid checksum format", "Formato checksum non valido"))?;
    ensure!(
        name == PACKAGE && hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()),
        tr("Invalid checksum", "Checksum non valido")
    );
    Ok(hex)
}

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn install(version: Version) -> Result<()> {
    ensure!(
        version > Version::parse(env!("CARGO_PKG_VERSION"))?,
        tr("Version is not newer", "Versione non più recente")
    );
    ensure!(
        std::env::current_exe()? == Path::new("/usr/bin/moxsmith"),
        tr(
            "Built-in update is available only for the official .deb package",
            "Aggiornamento integrato disponibile solo per il pacchetto .deb ufficiale"
        )
    );
    let status = system::local(&[
        "dpkg-query",
        "-W",
        "-f=${db:Status-Status} ${Version} ${Architecture}",
        "moxsmith",
    ])?;
    ensure!(
        status.trim() == format!("installed {} amd64", env!("CARGO_PKG_VERSION")),
        tr(
            "Installed package does not match this version",
            "Il pacchetto installato non coincide con questa versione"
        )
    );
    let _lock = jobs::exclusive_lock()?;
    let state = system::local(&[
        "systemctl",
        "show",
        "--property=ActiveState",
        "--value",
        "moxsmith-job.service",
    ])?;
    ensure!(
        matches!(state.trim(), "inactive" | "failed"),
        tr("A Moxsmith job is active", "Un job Moxsmith è in corso")
    );
    ensure!(
        system::local(&["dpkg", "--audit"])?.trim().is_empty(),
        tr("dpkg requires maintenance", "dpkg richiede manutenzione")
    );
    let repo = repository()?;
    let base = format!("https://github.com/{repo}/releases/download/v{version}");
    let dir = system::local(&["mktemp", "-d", "/var/tmp/moxsmith-update.XXXXXXXX"])?;
    let dir = dir.trim();
    ensure!(
        dir.strip_prefix("/var/tmp/moxsmith-update.")
            .is_some_and(|s| s.len() == 8 && s.bytes().all(|b| b.is_ascii_alphanumeric())),
        tr(
            "Invalid temporary directory",
            "Directory temporanea non valida"
        )
    );
    let tmp = Temp(PathBuf::from(dir));
    let package = tmp.0.join(PACKAGE);
    let path = package
        .to_str()
        .context(tr("Invalid path", "Percorso non valido"))?;
    println!(
        "{}",
        lf!(
            "Downloading Moxsmith {version}…",
            "Download di Moxsmith {version}…"
        )
    );
    let checksum = curl(&format!("{base}/SHA256SUMS"), "15", "4096", None)?;
    let expected = expected_digest(&checksum)?;
    curl(&format!("{base}/{PACKAGE}"), "120", "67108864", Some(path))?;
    ensure!(
        fs::metadata(&package)?.len() <= MAX_PACKAGE,
        tr("Package too large", "Pacchetto troppo grande")
    );
    let actual = format!("{:x}", Sha256::digest(fs::read(&package)?));
    ensure!(
        actual.eq_ignore_ascii_case(expected),
        tr(
            "SHA-256 checksum mismatch",
            "Checksum SHA-256 non corrispondente"
        )
    );
    for (field, value) in [
        ("Package", "moxsmith".to_owned()),
        ("Version", version.to_string()),
        ("Architecture", "amd64".to_owned()),
    ] {
        let actual = system::local(&["dpkg-deb", "-f", path, field])?;
        ensure!(
            actual.trim() == value,
            lf!(
                "Invalid package metadata: {field}",
                "Metadati pacchetto non validi: {field}"
            )
        );
    }
    println!(
        "{}",
        tr(
            "Checksum and metadata verified. Review the APT summary.",
            "Checksum e metadati verificati. Controlla il riepilogo APT."
        )
    );
    let status = Command::new("apt-get")
        .args(["install", "--only-upgrade", "--no-remove", path])
        .status()?;
    ensure!(
        status.success(),
        tr(
            "Installation failed; check APT before retrying",
            "Installazione non riuscita; controllare APT prima di riprovare"
        )
    );
    let installed = system::local(&[
        "dpkg-query",
        "-W",
        "-f=${db:Status-Status} ${Version} ${Architecture}",
        "moxsmith",
    ])?;
    ensure!(
        installed.trim() == format!("installed {version} amd64"),
        tr(
            "The new version is not installed",
            "La nuova versione non risulta installata"
        )
    );
    println!(
        "{}",
        tr(
            "Update complete. Restart moxsmith to use the new version.",
            "Aggiornamento concluso. Riavvia moxsmith per usare la nuova versione."
        )
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_numeric_and_strict() {
        assert!(Version::parse("0.10.0").unwrap() > Version::parse("0.2.9").unwrap());
        for bad in [
            "1.2",
            "1.2.3-beta",
            "1.02.3",
            "1.2.3/../../",
            "+1.2.3",
            "1.2.3.4",
        ] {
            assert!(Version::parse(bad).is_err());
        }
    }

    #[test]
    fn release_is_newer_and_stable() {
        let stable = r#"{"tag_name":"v0.10.0","draft":false,"prerelease":false}"#;
        assert_eq!(newer("0.2.0", stable).unwrap(), Some(Version([0, 10, 0])));
        assert_eq!(newer("0.10.0", stable).unwrap(), None);
        assert_eq!(newer("1.0.0", stable).unwrap(), None);
        assert!(newer("0.2.0", r#"{"tag_name":"v0.3.0","prerelease":true}"#).is_err());
        assert!(newer("0.2.0", r#"{"tag_name":"v0.3.0","draft":true}"#).is_err());
        assert!(newer("0.2.0", r#"{"tag_name":"v0.3.0/evil"}"#).is_err());
    }

    #[test]
    fn checksum_requires_exact_asset() {
        let sha = "a".repeat(64);
        let valid = format!("{sha}  {PACKAGE}\n");
        assert_eq!(expected_digest(&valid).unwrap(), sha);
        for invalid in [
            format!("{sha}  ../{PACKAGE}\n"),
            format!("{sha}  other.deb\n"),
            format!("{valid}{valid}"),
            format!("ab  {PACKAGE}\n"),
        ] {
            assert!(expected_digest(&invalid).is_err());
        }
    }
}
