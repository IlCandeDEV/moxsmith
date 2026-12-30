//! A reviewed job contains identifiers and fingerprints, never shell commands.
//! A systemd transient unit runs the entire job outside the terminal session.
use crate::{
    engine::{self, Step},
    inventory,
    storage::{self, LOG, STATE},
    system::{clean, local},
};
use anyhow::{Context, Result, bail, ensure};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::time::{SystemTime, UNIX_EPOCH};

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn log(id: u64) -> String {
    format!("{LOG}/{id}.log")
}

fn event(file: &mut File, msg: &str) -> Result<()> {
    writeln!(file, "{}  {}", now(), clean(msg))?;
    file.sync_data()?;
    Ok(())
}

fn execute<T>(
    entries: &[T],
    mut run: impl FnMut(&T) -> Result<String>,
    mut report: impl FnMut(usize, &T, &str) -> Result<()>,
) -> Result<()> {
    for (i, entry) in entries.iter().enumerate() {
        report(i, entry, "IN CORSO")?;
        match run(entry) {
            Ok(message) => report(i, entry, &format!("OK · {message}"))?,
            Err(err) => {
                report(i, entry, &format!("ERRORE · {err:#}"))?;
                for (j, other) in entries.iter().enumerate().skip(i + 1) {
                    report(j, other, "SALTATO")?;
                }
                return Err(err);
            }
        }
    }
    Ok(())
}

pub fn launch(steps: &[Step]) -> Result<u64> {
    storage::private_dir(STATE)?;
    storage::private_dir(LOG)?;
    let id = now();
    let mut plan = String::new();
    for s in steps.iter().filter(|s| s.changed) {
        plan.push_str(&format!("{}\t{}\t{}\n", s.node, s.key, s.fingerprint()));
    }
    ensure!(!plan.is_empty(), "Nessun aggiornamento disponibile");
    let mut f = storage::new_file(&log(id))?;
    let mut job = storage::new_file(&format!("{STATE}/{id}.plan"))?;
    job.write_all(plan.as_bytes())?;
    job.sync_all()?;
    drop(job);
    let path = std::env::current_exe()?;
    let path = path.to_str().context("Percorso eseguibile non UTF-8")?;
    ensure!(!path.contains('%'), "Percorso non supportato");
    event(&mut f, "CONFERMATO")?;
    for s in steps.iter().filter(|s| s.changed) {
        event(&mut f, &format!("PIANO · {}", s.line()))?
    }
    if let Err(e) = local(&[
        "systemd-run",
        "--quiet",
        "--collect",
        "--service-type=exec",
        "--expand-environment=no",
        "--unit=moxsmith-job",
        path,
        "--worker",
        &id.to_string(),
    ]) {
        event(
            &mut f,
            &format!("STOP · avvio fallito o job già attivo · {e:#}"),
        )?;
        let _ = fs::remove_file(format!("{STATE}/{id}.plan"));
        bail!("Avvio job fallito. Controllare systemctl status moxsmith-job")
    }
    Ok(id)
}

pub fn exclusive_lock() -> Result<File> {
    storage::private_dir(STATE)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .mode(0o600)
        .write(true)
        .open(format!("{STATE}/job.lock"))?;
    lock.try_lock()
        .context("Job o aggiornamento Moxsmith già attivo")?;
    Ok(lock)
}

fn run(id: u64, log: &mut File) -> Result<()> {
    let _lock = exclusive_lock()?;
    let path = format!("{STATE}/{id}.plan");
    ensure!(now().abs_diff(id) < 300, "Conferma scaduta");
    let text = fs::read_to_string(&path)?;
    storage::atomic(STATE, "latest", &id.to_string())?;
    fs::remove_file(path)?;
    let rows: Vec<_> = text
        .lines()
        .map(|line| {
            let v: Vec<_> = line.split('\t').collect();
            ensure!(v.len() == 3 && v[2].len() == 64, "Manifest non valido");
            Ok((v[0], v[1], v[2]))
        })
        .collect::<Result<_>>()?;
    ensure!(!rows.is_empty(), "Manifest vuoto");
    let inv = inventory::discover(&storage::load()?)?;
    execute(
        &rows,
        |&(node, key, hash)| {
            let item = inv
                .items
                .iter()
                .find(|i| i.node == node && i.key() == key)
                .context("Risorsa migrata, spenta o scomparsa")?;
            engine::apply(&inv.sys, item, hash)
        },
        |i, (_, key, _), result| {
            event(log, &format!("{}/{} · {key} · {result}", i + 1, rows.len()))
        },
    )
}

pub fn worker(id: u64) -> Result<()> {
    storage::private_dir(STATE)?;
    storage::private_dir(LOG)?;
    let mut f = OpenOptions::new().append(true).open(log(id))?;
    let result = run(id, &mut f);
    match &result {
        Ok(()) => event(&mut f, "FINE · verifiche completate")?,
        Err(e) => event(&mut f, &format!("STOP · {e:#}"))?,
    }
    result
}

pub fn latest() -> Result<u64> {
    Ok(fs::read_to_string(format!("{STATE}/latest"))
        .context("Nessuna esecuzione registrata")?
        .trim()
        .parse()?)
}

pub fn status(id: u64) -> Result<String> {
    let mut text = fs::read_to_string(log(id))?;
    if !finished(&text) {
        let s = local(&[
            "systemctl",
            "show",
            "--property=ActiveState",
            "--value",
            "moxsmith-job.service",
        ])?;
        if !matches!(s.trim(), "active" | "activating" | "deactivating") {
            text = fs::read_to_string(log(id))?;
            if !finished(&text) {
                text.push_str(
                    "STOP · job assente, esito incerto. Verificare journalctl -u moxsmith-job\n",
                );
            }
        }
    }
    Ok(text)
}
pub fn finished(text: &str) -> bool {
    text.lines().last().is_some_and(|s| {
        s.contains("  FINE ·") || s.contains("  STOP ·") || s.starts_with("STOP ·")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stop_on_error() {
        let mut started = Vec::new();
        let mut result = Vec::new();
        let err = execute(
            &[1, 2, 3],
            |&n| {
                started.push(n);
                ensure!(n != 2, "health");
                Ok("OK".into())
            },
            |_, _, s| {
                result.push(s.to_owned());
                Ok(())
            },
        );
        assert!(err.is_err());
        assert_eq!(started, [1, 2]);
        assert_eq!(result.last().unwrap(), "SALTATO");
        assert!(!finished("123  IN CORSO"));
        assert!(finished("123  STOP · health\n"));
    }
}

#[cfg(test)]
mod audit_tests {
    use super::*;
    #[test]
    fn persistent_private_log() {
        use std::os::unix::fs::PermissionsExt;
        let path =
            std::env::temp_dir().join(format!("moxsmith-test-{}-{}", std::process::id(), now()));
        let mut f = storage::new_file(path.to_str().unwrap()).unwrap();
        event(&mut f, "JOB\nIN CORSO").unwrap();
        event(&mut f, "FINE · OK").unwrap();
        drop(f);
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
        fs::remove_file(path).unwrap();
        assert!(finished(&text));
        assert_eq!(text.lines().count(), 2);
    }
}
