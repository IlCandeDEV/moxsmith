use crate::locale::{lf, tr};
use crate::{
    compose,
    inventory::{self, Inventory, Item, Kind},
    storage::{self, Exclusions},
    system::{System, clean},
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[derive(Clone, Debug)]
pub struct Step {
    pub key: String,
    pub node: String,
    pub detail: String,
    pub detail_it: String,
    pub proof: String,
    pub changed: bool,
}
impl Step {
    pub fn fingerprint(&self) -> String {
        format!(
            "{:x}",
            Sha256::digest(format!(
                "{}\n{}\n{}\n{}\n{}",
                self.node, self.key, self.detail, self.proof, self.changed
            ))
        )
    }
    pub fn line(&self) -> String {
        format!(
            "{} · {} · {} · {}",
            self.node,
            self.key,
            if self.changed {
                tr("Update", "Aggiorna")
            } else {
                tr("Unchanged", "Invariato")
            },
            tr(&self.detail, &self.detail_it)
        )
    }
}
pub type Selection = BTreeSet<String>;

fn simulate_apt(out: &str, host: bool) -> Result<Vec<String>> {
    let mut changes = vec![];
    let mut count = None;
    for line in out.lines() {
        let w = line.split_whitespace().collect::<Vec<_>>();
        ensure!(
            !line.starts_with("Remv ") && !line.starts_with("Purg "),
            tr("APT proposes package removals", "APT propone rimozioni")
        );
        if line.starts_with("Inst ") {
            let name = w
                .get(1)
                .context(tr("Package name missing", "Nome pacchetto assente"))?;
            let version = line
                .split_once('(')
                .and_then(|(_, s)| s.split_whitespace().next())
                .context(tr("Version missing", "Versione assente"))?;
            if host && matches!(*name, "pve-manager" | "proxmox-ve") {
                ensure!(
                    version.starts_with("9."),
                    tr(
                        "Proxmox major version change blocked",
                        "Cambio major Proxmox bloccato"
                    )
                )
            }
            changes.push(format!("{name}={version}"));
        }
        if line.contains(" upgraded,") && line.contains(" newly installed,") {
            ensure!(
                line.contains(" 0 to remove") && !line.contains(" downgraded"),
                tr(
                    "APT proposes removals or downgrades",
                    "APT propone rimozioni o downgrade"
                )
            );
            count = Some(w[0].parse::<usize>()? + w[2].parse::<usize>()?);
        }
    }
    ensure!(
        count == Some(changes.len()),
        tr(
            "Unrecognized or incomplete APT summary",
            "Riepilogo APT non riconosciuto o incompleto"
        )
    );
    Ok(changes)
}

fn simulate_apk(out: &str) -> Result<Vec<String>> {
    let mut changes = vec![];
    for line in out.lines().filter(|l| l.starts_with('(')) {
        ensure!(
            [
                " Upgrading ",
                " Installing ",
                " Replacing ",
                " Reinstalling "
            ]
            .iter()
            .any(|v| line.contains(v)),
            tr("Unexpected APK operation", "Operazione APK non prevista")
        );
        changes.push(line.to_string());
    }
    ensure!(
        !changes.is_empty() || out.lines().any(|s| s.starts_with("OK:")),
        tr(
            "Cannot interpret APK simulation",
            "Simulazione APK non interpretabile"
        )
    );
    Ok(changes)
}

fn alpine(item: &Item) -> bool {
    matches!(&item.kind,Kind::Guest(s) if s=="alpine")
}

fn health(sys: &System, item: &Item) -> Result<()> {
    let read = |args: &[&str]| sys.read(&item.node, item.ct, args);
    if matches!(item.kind, Kind::Host) {
        read(&["systemctl", "is-active", "--quiet", "pve-cluster"])?;
        for service in ["pvedaemon", "pveproxy", "pvestatd"] {
            read(&["systemctl", "is-active", "--quiet", service])
                .with_context(|| lf!("{service} inactive", "{service} inattivo"))?;
        }
    }
    if !matches!(item.kind, Kind::Compose(..)) {
        if alpine(item) {
            read(&["apk", "info", "-e", "apk-tools"])?;
        } else {
            ensure!(
                read(&["dpkg", "--audit"])?.trim().is_empty(),
                tr(
                    "dpkg reports incomplete packages",
                    "dpkg segnala pacchetti incompleti"
                )
            )
        }
        if item.ct.is_some() {
            read(&[
                "sh",
                "-ec",
                r#"if [ -d /run/systemd/system ]; then systemctl is-system-running --quiet; fi
if command -v docker >/dev/null 2>&1; then
 docker info --format '{{.ServerVersion}}' >/dev/null
 bad=$(docker ps -q --filter health=unhealthy)
 test -z "$bad"
fi"#,
            ])
            .context(tr("CT services are unhealthy", "Servizi del CT non sani"))?;
        }
    }
    Ok(())
}

pub fn inspect(sys: &System, item: &Item, refresh: bool, ex: &Exclusions) -> Result<Step> {
    inventory::guard(sys, item, ex)?;
    health(sys, item)?;
    let read = |args: &[&str]| sys.read(&item.node, item.ct, args);
    let space = read(&["df", "-Pk", "/"])?;
    let free = space
        .lines()
        .last()
        .and_then(|s| s.split_whitespace().nth(3))
        .context(tr("Unknown free space", "Spazio libero sconosciuto"))?
        .parse::<u64>()?;
    ensure!(
        free >= 524288,
        tr(
            "Less than 512 MiB free on root filesystem",
            "Meno di 512 MiB liberi sulla root"
        )
    );
    let (detail, detail_it, proof, changed) = if matches!(item.kind, Kind::Compose(..)) {
        compose::check(sys, item)?
    } else {
        let packages = if alpine(item) {
            if refresh {
                read(&["apk", "update"])
                    .context(tr("Refreshing APK indexes", "Aggiornamento indici APK"))?;
            }
            simulate_apk(&read(&[
                "apk",
                "--simulate",
                "--no-network",
                "--no-progress",
                "upgrade",
            ])?)?
        } else {
            if refresh {
                read(&["apt-get", "-o", "APT::Update::Error-Mode=any", "update"])
                    .context(tr("Refreshing APT indexes", "Aggiornamento indici APT"))?;
            }
            read(&["sh","-ec","for i in /var/lib/apt/lists/*_Packages*; do [ ! -s \"$i\" ] || exit 0; done; exit 1"]).context(tr("APT indexes missing; prepare with index refresh", "Indici APT assenti, usare la preparazione con aggiornamento indici"))?;
            simulate_apt(
                &read(&["apt-get", "-s", "--no-remove", "dist-upgrade"])?,
                item.ct.is_none(),
            )?
        };
        let n = packages.len();
        let kernel = packages
            .iter()
            .any(|p| p.starts_with("proxmox-kernel") || p.starts_with("linux-image"));
        let mut detail = format!("{n} packages");
        let mut detail_it = format!("{n} pacchetti");
        if kernel {
            detail.push_str(" · kernel, review reboot");
            detail_it.push_str(" · kernel, verificare riavvio");
        }
        if n > 0 {
            detail.push_str(" · ");
            detail.push_str(&packages.join(", "));
            detail_it.push_str(" · ");
            detail_it.push_str(&packages.join(", "));
        }
        (
            clean(&detail),
            clean(&detail_it),
            packages.join("\n"),
            n > 0,
        )
    };
    Ok(Step {
        node: item.node.clone(),
        key: item.key(),
        detail,
        detail_it,
        proof,
        changed,
    })
}

pub fn plan(
    inv: &Inventory,
    selected: &Selection,
    ex: &Exclusions,
    refresh: bool,
    demo: bool,
    mut progress: impl FnMut(String),
) -> Result<Vec<Step>> {
    let mut items = inv
        .items
        .iter()
        .filter(|i| selected.contains(&i.key()))
        .collect::<Vec<_>>();
    ensure!(
        !items.is_empty() && items.len() == selected.len(),
        tr(
            "Empty or stale selection",
            "Selezione vuota o non aggiornata"
        )
    );
    items.sort_by_key(|i| i.priority(&inv.sys.local));
    let mut steps = Vec::new();
    for item in items {
        ensure!(
            !item.excluded(ex) && item.problem.is_none(),
            lf!("{} unavailable", "{} non disponibile", item.key())
        );
        progress(item.key());
        let step = if demo {
            let (detail, detail_it, changed) = match item.kind {
                Kind::Host => (
                    "3 packages · pve-manager, pve-docs, libpve-common-perl",
                    "3 pacchetti · pve-manager, pve-docs, libpve-common-perl",
                    true,
                ),
                Kind::Guest(_) => (
                    "2 packages · curl, libcurl4",
                    "2 pacchetti · curl, libcurl4",
                    true,
                ),
                Kind::Compose(..) if item.name.ends_with("cache") => {
                    ("Current image", "Immagine attuale", false)
                }
                Kind::Compose(..) => (
                    "New image · health check",
                    "Nuova immagine · verifica healthcheck",
                    true,
                ),
            };
            Step {
                key: item.key(),
                node: item.node.clone(),
                changed,
                detail: detail.into(),
                detail_it: detail_it.into(),
                proof: String::new(),
            }
        } else {
            ensure!(
                storage::load()? == *ex,
                tr(
                    "Exclusions changed; restart",
                    "Esclusioni modificate, riavviare"
                )
            );
            inspect(&inv.sys, item, refresh, ex).with_context(|| item.key())?
        };
        steps.push(step);
    }
    Ok(steps)
}

pub fn apply(sys: &System, item: &Item, fingerprint: &str) -> Result<String> {
    let step = inspect(sys, item, false, &storage::load()?)?;
    ensure!(
        step.changed && step.fingerprint() == fingerprint,
        tr(
            "Plan changed; prepare a new review",
            "Piano cambiato, preparare un nuovo riepilogo"
        )
    );
    let guard = || inventory::guard(sys, item, &storage::load()?);
    let containers = || -> Result<BTreeSet<String>> {
        if !matches!(item.kind, Kind::Guest(_)) {
            return Ok(BTreeSet::new());
        }
        let ids = sys.read(
            &item.node,
            item.ct,
            &[
                "sh",
                "-ec",
                "if command -v docker >/dev/null 2>&1; then docker ps -q --no-trunc; fi",
            ],
        )?;
        Ok(ids.lines().map(String::from).collect())
    };
    let before = containers()?;
    guard()?;
    match &item.kind {
        Kind::Compose(..) => compose::update(sys, item, &step.proof, guard)?,
        Kind::Guest(os) if os == "alpine" => {
            sys.apply(&item.node, item.ct, &["apk", "--no-progress", "upgrade"])?;
        }
        Kind::Host | Kind::Guest(_) => {
            sys.apply(
                &item.node,
                item.ct,
                &[
                    "env",
                    "DEBIAN_FRONTEND=noninteractive",
                    "NEEDRESTART_MODE=l",
                    "apt-get",
                    "-y",
                    "--no-remove",
                    "-o",
                    "Dpkg::Options::=--force-confold",
                    "dist-upgrade",
                ],
            )?;
        }
    }
    guard()?;
    health(sys, item).context(tr("Final check failed", "Controllo finale fallito"))?;
    ensure!(
        before.is_subset(&containers()?),
        tr(
            "A previously running Docker container is no longer running",
            "Un container Docker precedentemente attivo non è più in esecuzione"
        )
    );
    if !matches!(item.kind, Kind::Compose(..)) {
        let flag = sys.read(
            &item.node,
            item.ct,
            &[
                "sh",
                "-c",
                "if [ -e /run/reboot-required ]; then echo reboot; fi",
            ],
        )?;
        if flag.trim() == "reboot" || step.detail.contains("kernel,") {
            return Ok(tr(
                "Review manual reboot requirement",
                "Verificare il riavvio manuale",
            )
            .into());
        }
    }
    Ok(tr("Verified", "Verificato").into())
}

pub fn demo() -> Inventory {
    let mut items = vec![];
    let host = |node: &str| Item {
        node: node.into(),
        ct: None,
        kind: Kind::Host,
        name: node.into(),
        problem: None,
    };
    for (node, id, name, os, services) in [
        (
            "node-alpha",
            501,
            "webstack",
            "debian",
            vec!["frontend", "cache"],
        ),
        ("node-alpha", 502, "sample-tools", "alpine", vec![]),
        (
            "node-beta",
            503,
            "sample-app",
            "ubuntu",
            vec!["backend", "worker"],
        ),
    ] {
        if id != 502 {
            items.push(host(node))
        }
        let ct = Item {
            ct: Some(id),
            kind: Kind::Guest(os.into()),
            name: format!("{id} {name}"),
            ..host(node)
        };
        items.push(ct.clone());
        for s in services {
            items.push(Item {
                kind: Kind::Compose(name.into(), s.into()),
                name: format!("{name}/{s}"),
                problem: (s == "worker").then(|| {
                    tr(
                        "Container health check: unhealthy",
                        "Healthcheck container: unhealthy",
                    )
                    .into()
                }),
                ..ct.clone()
            });
        }
    }
    Inventory {
        sys: System {
            addresses: Default::default(),
            local: "node-alpha".into(),
        },
        status: "demo-cluster · quorum OK · QDevice OK".into(),
        items,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn language_does_not_change_approved_plan() {
        use crate::locale::{self, Language};
        let inv = demo();
        let ex = Exclusions::new();
        let selected = inv
            .items
            .iter()
            .filter(|i| i.problem.is_none())
            .map(Item::key)
            .collect();
        locale::set(Language::English);
        let en = plan(&inv, &selected, &ex, false, true, drop).unwrap();
        assert!(en.iter().any(|s| s.line().contains("packages")));
        locale::set(Language::Italian);
        let it = plan(&inv, &selected, &ex, false, true, drop).unwrap();
        assert!(it.iter().any(|s| s.line().contains("pacchetti")));
        assert!(
            en.iter()
                .zip(&it)
                .all(|(a, b)| a.fingerprint() == b.fingerprint())
        );
        locale::set(Language::English);
    }

    #[test]
    fn apt_parser() {
        let out = "1 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\nInst pve-manager [9.1] (9.2 repo [amd64])";
        assert_eq!(simulate_apt(out, true).unwrap(), ["pve-manager=9.2"]);
        for v in [
            out.replace("9.2", "10.0"),
            out.replace("0 to remove", "1 to remove"),
            out.replace("1 upgraded", "2 upgraded"),
            format!("Remv foo\n{out}"),
        ] {
            assert!(simulate_apt(&v, true).is_err())
        }
    }
    #[test]
    fn apk_parser() {
        assert_eq!(
            simulate_apk("(1/1) Upgrading curl (1 -> 2)\nOK: 1 MiB")
                .unwrap()
                .len(),
            1
        );
        assert!(simulate_apk("(1/1) Purging curl").is_err());
    }
    #[test]
    fn excludes_subtrees_and_orders() {
        let inv = demo();
        let mut ex = Exclusions::new();
        ex.insert("ct/501".into());
        let s = inv
            .items
            .iter()
            .filter(|i| !i.excluded(&ex) && i.problem.is_none())
            .map(Item::key)
            .collect();
        let steps = plan(&inv, &s, &ex, false, true, drop).unwrap();
        assert_eq!(steps[0].key, "compose/503/sample-app/backend");
        assert_eq!(steps.last().unwrap().key, "node/node-alpha");
        assert!(steps.iter().all(|s| !s.key.contains("501")));
        ex.insert("node/node-beta".into());
        assert!(plan(&inv, &s, &ex, false, true, drop).is_err());
    }
}
