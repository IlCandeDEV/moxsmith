mod compose;
mod engine;
mod inventory;
mod jobs;
mod locale;
mod storage;
mod system;
#[cfg(test)]
mod testbed;
mod tree;
mod ui;
mod update;
use anyhow::{Result, bail, ensure};
use locale::{lf, tr};

const HELP_EN: &str = "Moxsmith · Proxmox VE 9 maintenance
  moxsmith                      Interactive TUI with final confirmation
  moxsmith --demo               Simulated TUI, no cluster access
  moxsmith --dry-run            Check eligible resources using local indexes
  moxsmith --demo --dry-run     Offline text example
  moxsmith --status [ID]        Read the most recent log or a specific job
  moxsmith --check-update       Check for a newer release
  moxsmith --version            Version";
const HELP_IT: &str = "Moxsmith · manutenzione Proxmox VE 9
  moxsmith                      TUI con conferma finale
  moxsmith --demo               TUI simulata, nessun accesso al cluster
  moxsmith --dry-run            Controlla tutte le risorse idonee con indici locali
  moxsmith --demo --dry-run     Esempio testuale offline
  moxsmith --status [ID]        Leggi il log più recente o un job specifico
  moxsmith --check-update       Controlla la disponibilità di una nuova versione
  moxsmith --version            Versione";

fn dry_run(demo: bool) -> Result<()> {
    let ex = if demo {
        storage::Exclusions::from(["ct/502".into()])
    } else {
        storage::load()?
    };
    let inv = if demo {
        engine::demo()
    } else {
        inventory::discover(&ex)?
    };
    println!(
        "{}",
        lf!(
            "{}DRY-RUN · {} · local indexes, no installation",
            "{}DRY-RUN · {} · indici locali, nessuna installazione",
            if demo { "DEMO · " } else { "" },
            inv.status
        )
    );
    let mut selected = engine::Selection::new();
    for i in &inv.items {
        if i.excluded(&ex) {
            println!("{}", lf!("{} · excluded", "{} · escluso", i.key()))
        } else if let Some(reason) = &i.problem {
            println!(
                "{}",
                lf!(
                    "{} · skipped · {reason}",
                    "{} · saltato · {reason}",
                    i.key()
                )
            )
        } else {
            selected.insert(i.key());
        }
    }
    if selected.is_empty() {
        println!("{}", tr("No eligible resources", "Nessuna risorsa idonea"));
        return Ok(());
    }
    let steps = engine::plan(&inv, &selected, &ex, false, demo, drop)?;
    for s in steps {
        println!("{}", s.line())
    }
    Ok(())
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let args = args.iter().map(String::as_str).collect::<Vec<_>>();
    match args.as_slice() {
        ["--help" | "-h"] => {
            println!("{}", tr(HELP_EN, HELP_IT));
            return Ok(());
        }
        ["--version" | "-V"] => {
            println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        ["--demo"] => return ui::start(true),
        ["--demo", "--dry-run"] | ["--dry-run", "--demo"] => return dry_run(true),
        []
        | ["--dry-run"]
        | ["--check-update"]
        | ["--status"]
        | ["--status", _]
        | ["--worker", _] => {}
        _ => bail!(tr(HELP_EN, HELP_IT)),
    }
    ensure!(
        cfg!(target_os = "linux") && unsafe { libc::geteuid() } == 0,
        tr(
            "Run as root on Proxmox VE 9 or try --demo",
            "Avviare da root su Proxmox VE 9 o provare --demo"
        )
    );
    // All non-demo subprocesses use the host's standard administrative PATH.
    // SAFETY: single-threaded startup, before terminal initialization.
    unsafe { std::env::set_var("PATH", "/usr/sbin:/usr/bin:/sbin:/bin") };
    match locale::load() {
        Ok(lang) => locale::set(lang),
        Err(_) => eprintln!("Invalid language preference; using English. Change it in Settings."),
    }
    match args.as_slice() {
        [] => ui::start(false),
        ["--check-update"] => {
            match update::check()? {
                Some(version) => {
                    println!(
                        "{}",
                        lf!(
                            "Moxsmith {version} available · start the TUI to update",
                            "Disponibile Moxsmith {version} · avvia la TUI per aggiornare"
                        )
                    )
                }
                None => println!("{}", tr("Moxsmith is up to date", "Moxsmith è aggiornato")),
            }
            Ok(())
        }
        ["--dry-run"] => dry_run(false),
        ["--worker", id] => jobs::worker(id.parse()?),
        ["--status", rest @ ..] => {
            let id = match rest {
                [id] => id.parse()?,
                _ => jobs::latest()?,
            };
            println!("Job {id}\n{}", jobs::status(id)?);
            Ok(())
        }
        _ => unreachable!(),
    }
}
