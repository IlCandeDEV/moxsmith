use crate::locale::tr;
use crate::system::safe_name;
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::Path;

pub const ETC: &str = "/etc/moxsmith";
pub const STATE: &str = "/var/lib/moxsmith";
pub const LOG: &str = "/var/log/moxsmith";
pub type Exclusions = BTreeSet<String>;

pub fn private_dir(path: &str) -> Result<()> {
    let p = Path::new(path);
    if !p.try_exists()? {
        fs::DirBuilder::new().mode(0o700).create(p)?;
    }
    let m = p.symlink_metadata()?;
    ensure!(
        m.is_dir() && m.uid() == 0 && m.mode() & 0o077 == 0,
        crate::locale::lf!(
            "{path} must be a root-owned directory with mode 0700",
            "{path} deve essere una directory root con permessi 0700"
        )
    );
    Ok(())
}

pub fn new_file(path: &str) -> Result<File> {
    Ok(OpenOptions::new()
        .mode(0o600)
        .write(true)
        .create_new(true)
        .open(path)?)
}

pub fn atomic(dir: &str, name: &str, text: &str) -> Result<()> {
    private_dir(dir)?;
    let tmp = format!("{dir}/.{name}.{}.tmp", std::process::id());
    let mut f = new_file(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    fs::rename(tmp, format!("{dir}/{name}"))?;
    File::open(dir)?.sync_all()?;
    Ok(())
}

fn parse(text: &str) -> Result<Exclusions> {
    let mut keys = Exclusions::new();
    for line in text.lines() {
        let key = line.trim();
        if key.is_empty() || key.starts_with('#') {
            continue;
        }
        let parts = key.split('/').collect::<Vec<_>>();
        let is_id = |s: &str| {
            s.parse::<u32>()
                .is_ok_and(|id| id > 0 && id.to_string() == s)
        };
        ensure!(
            match parts.as_slice() {
                ["node", name] => safe_name(name),
                ["ct", id] => is_id(id),
                ["compose", id, p, s] => is_id(id) && safe_name(p) && safe_name(s),
                _ => false,
            },
            crate::locale::lf!(
                "Invalid rule in {ETC}/exclude",
                "Regola non valida in {ETC}/exclude"
            )
        );
        keys.insert(key.to_string());
    }
    Ok(keys)
}

pub fn load() -> Result<Exclusions> {
    #[cfg(test)]
    if crate::testbed::active() {
        return Ok(Exclusions::new());
    }
    let p = Path::new(ETC).join("exclude");
    if !Path::new(ETC).try_exists()? {
        return Ok(Exclusions::new());
    }
    private_dir(ETC)?;
    match fs::symlink_metadata(&p) {
        Ok(m) => ensure!(
            m.is_file() && m.uid() == 0 && m.mode() & 0o022 == 0,
            tr("Unsafe exclusions file", "File esclusioni non sicuro")
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Exclusions::new()),
        Err(e) => return Err(e.into()),
    }
    parse(&fs::read_to_string(p)?)
}

pub fn save(old: &Exclusions, new: &Exclusions) -> Result<()> {
    private_dir(ETC)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .mode(0o600)
        .write(true)
        .open(format!("{ETC}/.lock"))?;
    lock.try_lock()
        .context(tr("Exclusions are being edited", "Esclusioni in modifica"))?;
    ensure!(
        &load()? == old,
        tr(
            "Exclusions changed; reopen the TUI",
            "Esclusioni modificate, riaprire la TUI"
        )
    );
    let text = new.iter().map(|k| format!("{k}\n")).collect::<String>();
    ensure!(
        parse(&text)? == *new,
        tr("Invalid exclusions", "Esclusioni non valide")
    );
    atomic(ETC, "exclude", &text)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exclusions() {
        assert_eq!(
            parse("# test\nnode/lab-3\nct/502\ncompose/501/main/app")
                .unwrap()
                .len(),
            3
        );
        for bad in [
            "ct/0502",
            "ct/bad",
            "node/../../h",
            "node/-bad",
            "compose/501/a",
        ] {
            assert!(parse(bad).is_err())
        }
    }
}
