use crate::locale::{lf, tr};
use crate::{
    compose,
    storage::Exclusions,
    system::{System, json, local, safe_name},
};
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Host,
    Guest(String),
    Compose(String, String),
}
#[derive(Debug, Clone)]
pub struct Item {
    pub node: String,
    pub ct: Option<u32>,
    pub kind: Kind,
    pub name: String,
    pub problem: Option<String>,
}
impl Item {
    pub fn key(&self) -> String {
        match &self.kind {
            Kind::Host => format!("node/{}", self.node),
            Kind::Guest(_) => format!("ct/{}", self.ct.unwrap()),
            Kind::Compose(p, s) => format!("compose/{}/{p}/{s}", self.ct.unwrap()),
        }
    }
    pub fn excluded(&self, ex: &Exclusions) -> bool {
        ex.contains(&format!("node/{}", self.node))
            || self.ct.is_some_and(|id| ex.contains(&format!("ct/{id}")))
            || ex.contains(&self.key())
    }
    pub fn label(&self) -> &str {
        match &self.kind {
            Kind::Host => "PVE",
            Kind::Guest(os) => os,
            Kind::Compose(..) => "Compose",
        }
    }
    pub fn priority(&self, local: &str) -> u8 {
        match self.kind {
            Kind::Compose(..) => 0,
            Kind::Guest(_) => 1,
            Kind::Host => 2 + u8::from(local == self.node),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Inventory {
    pub sys: System,
    pub status: String,
    pub items: Vec<Item>,
}

fn pve(path: &str, expr: &'static str) -> Result<String> {
    let s = local(&[
        "timeout",
        "30",
        "pvesh",
        "get",
        path,
        "--output-format",
        "json",
    ])?;
    json(&s, expr, &[]).with_context(|| lf!("Response {path}", "Risposta {path}"))
}
const STATUS: &str = r#"
    for my $r (@$j) {
        if ($r->{type} eq 'node') {row('node',$r->{name},$r->{local}?1:0,$r->{online}?1:0,$r->{ip}//'')}
        if ($r->{type} eq 'cluster') {row('cluster',$r->{name},$r->{quorate}?1:0, $r->{nodes})}
    }"#;
const CTS: &str = r#"
    for my $r (@$j) {next unless $r->{type} eq 'lxc';
        row($r->{node},$r->{vmid},$r->{name}//'lxc',$r->{status},$r->{template}?1:0);
    }"#;

#[derive(Debug)]
pub struct Cluster {
    pub local: String,
    pub nodes: BTreeMap<String, bool>,
    addresses: BTreeMap<String, std::net::IpAddr>,
    pub status: String,
    pub clustered: bool,
}
fn cluster(text: &str, configured: bool) -> Result<Cluster> {
    let mut nodes = BTreeMap::new();
    let mut addresses = BTreeMap::new();
    let mut name = None;
    let mut here = None;
    for line in text.lines() {
        let v = line.split('\t').collect::<Vec<_>>();
        ensure!(
            matches!(v.len(), 4 | 5) && safe_name(v[1]),
            tr("Invalid cluster format", "Formato cluster non valido")
        );
        match v[0] {
            "cluster" => {
                ensure!(
                    v[2] == "1" && name.is_none(),
                    tr("Cluster has no quorum", "Cluster senza quorum")
                );
                name = Some((v[1], v[3].parse::<usize>()?));
            }
            "node" => {
                if let Some(ip) = v.get(4).filter(|s| !s.is_empty()) {
                    addresses.insert(
                        v[1].to_owned(),
                        ip.parse()
                            .context(tr("Invalid node IP", "IP nodo non valido"))?,
                    );
                }
                ensure!(
                    nodes.insert(v[1].to_owned(), v[3] == "1").is_none(),
                    tr("Duplicate node", "Nodo duplicato")
                );
                if v[2] == "1" {
                    ensure!(
                        here.replace(v[1].to_owned()).is_none(),
                        tr("Multiple local nodes", "Più nodi locali")
                    )
                }
            }
            _ => bail!(tr("Unknown type", "Tipo sconosciuto")),
        }
    }
    let local = here.context(tr("Local node missing", "Nodo locale assente"))?;
    ensure!(
        nodes[&local],
        tr("Local node offline", "Nodo locale offline")
    );
    let status = if let Some((n, count)) = name {
        ensure!(
            configured && nodes.len() == count,
            tr(
                "Incomplete cluster inventory",
                "Inventario cluster incompleto"
            )
        );
        format!("{n} · quorum OK")
    } else {
        ensure!(
            !configured && nodes.len() == 1,
            tr(
                "Unable to verify quorum",
                "Impossibile verificare il quorum"
            )
        );
        "Standalone".to_string()
    };
    Ok(Cluster {
        local,
        nodes,
        addresses,
        status,
        clustered: configured,
    })
}

fn votes(report: &str, device: bool) -> Result<()> {
    let field = |key: &str| {
        report.lines().find_map(|s| {
            s.split_once(':')
                .filter(|(k, _)| k.trim() == key)
                .map(|(_, v)| v.trim())
        })
    };
    ensure!(
        field("Quorate") == Some("Yes"),
        tr("Corosync has no quorum", "Corosync senza quorum")
    );
    let count = |key| -> Result<u32> {
        Ok(field(key)
            .and_then(|v| v.split_whitespace().next())
            .context(tr("Votes unavailable", "Voti non disponibili"))?
            .parse()?)
    };
    let needed = count("Quorum")?;
    ensure!(
        needed > 0 && count("Total votes")? >= needed,
        tr("Insufficient votes", "Voti insufficienti")
    );
    if device
        || field("Flags")
            .unwrap_or("")
            .to_ascii_lowercase()
            .contains("qdevice")
    {
        let alive = report
            .lines()
            .filter(|s| s.contains("(local)"))
            .any(|s| s.split_whitespace().any(|f| f.starts_with("A,")));
        ensure!(
            alive,
            tr(
                "QDevice unreachable or unverifiable",
                "QDevice non raggiungibile o non verificabile"
            )
        );
    }
    Ok(())
}

pub fn current() -> Result<Cluster> {
    #[cfg(test)]
    if crate::testbed::active() {
        return cluster(&pve("/cluster/status", STATUS)?, false);
    }
    let cfg = std::path::Path::new("/etc/pve/corosync.conf");
    let mut c = cluster(&pve("/cluster/status", STATUS)?, cfg.try_exists()?)?;
    if c.clustered {
        let q = std::fs::read_to_string(cfg)?
            .lines()
            .any(|s| s.trim_start().starts_with("device") && s.contains('{'));
        votes(&local(&["timeout", "20", "pvecm", "status"])?, q)?;
        if q {
            c.status.push_str(" · QDevice OK")
        }
    }
    Ok(c)
}

pub fn os(release: &str) -> Result<String> {
    let id = release
        .lines()
        .find_map(|s| s.strip_prefix("ID="))
        .context(tr("OS ID missing", "ID OS assente"))?
        .trim_matches(['"', '\'']);
    ensure!(safe_name(id), tr("Invalid OS ID", "ID OS non valido"));
    Ok(id.to_string())
}

pub fn guard(sys: &System, item: &Item, ex: &Exclusions) -> Result<()> {
    ensure!(
        !item.excluded(ex) && item.problem.is_none(),
        tr(
            "Resource excluded or unavailable",
            "Risorsa esclusa o non disponibile"
        )
    );
    let c = current()?;
    ensure!(
        c.local == sys.local && c.nodes.get(&item.node) == Some(&true),
        tr("Node missing or offline", "Nodo assente o offline")
    );
    let read = |args: &[&str]| sys.read(&item.node, None, args);
    ensure!(
        read(&["hostname", "-s"])?.trim() == item.node,
        tr(
            "Node identity differs from inventory",
            "Identità nodo diversa dall'inventario"
        )
    );
    ensure!(
        c.addresses.get(&item.node) == sys.addresses.get(&item.node),
        tr(
            "Node address changed; reload inventory",
            "Indirizzo nodo cambiato, rileggere inventario"
        )
    );
    ensure!(
        read(&["pveversion"])?.starts_with("pve-manager/9."),
        tr("Proxmox VE 9.x required", "Supportato Proxmox VE 9.x")
    );
    if c.clustered && item.node != sys.local {
        let cfg = read(&["cat", "/etc/pve/corosync.conf"])?;
        ensure!(
            cfg == std::fs::read_to_string("/etc/pve/corosync.conf")?,
            tr(
                "Cluster configuration differs",
                "Configurazione cluster diversa"
            )
        );
        votes(
            &read(&["pvecm", "status"])?,
            cfg.lines()
                .any(|s| s.trim_start().starts_with("device") && s.contains('{')),
        )?;
    }
    if let Some(id) = item.ct {
        let n = id.to_string();
        ensure!(
            read(&["pct", "status", &n])?.trim() == "status: running",
            lf!("CT {id} stopped or migrated", "CT {id} spento o migrato")
        );
        let cfg = read(&["pct", "config", &n])?;
        ensure!(
            !cfg.lines()
                .any(|s| s.starts_with("lock:") || s == "template: 1"),
            lf!("CT {id} locked or template", "CT {id} bloccato o template")
        );
        if let Kind::Guest(ref expected) = item.kind {
            ensure!(
                os(&sys.read(&item.node, item.ct, &["cat", "/etc/os-release"])?)? == *expected,
                tr("Operating system changed", "Sistema operativo cambiato")
            );
        }
    }
    Ok(())
}

pub fn discover(ex: &Exclusions) -> Result<Inventory> {
    discover_with_progress(ex, |_, _| {})
}

// Count nodes and LXC entries, including those skipped. Compose services are
// discovered inside each LXC and cannot be counted before discovery.
pub fn discover_with_progress(
    ex: &Exclusions,
    mut progress: impl FnMut(Option<(usize, usize)>, String),
) -> Result<Inventory> {
    progress(
        None,
        tr("Checking cluster status…", "Verifica stato cluster…").into(),
    );
    let c = current()?;
    let sys = System {
        local: c.local,
        addresses: c.addresses,
    };
    let mut items = Vec::new();
    let mut guests = BTreeMap::new();
    progress(
        None,
        tr("Reading LXC inventory…", "Lettura inventario LXC…").into(),
    );
    for line in pve("/cluster/resources", CTS)?.lines() {
        let v = line.split('\t').collect::<Vec<_>>();
        ensure!(
            v.len() == 5 && c.nodes.contains_key(v[0]),
            tr("Inconsistent LXC inventory", "Inventario LXC incoerente")
        );
        let id = v[1].parse::<u32>()?;
        ensure!(
            guests
                .insert(id, v.iter().map(|s| s.to_string()).collect::<Vec<_>>())
                .is_none(),
            tr("Duplicate LXC ID", "ID LXC duplicato")
        );
    }
    let total = c.nodes.len() + guests.len();
    let mut completed = 0;
    for (node, online) in &c.nodes {
        progress(Some((completed, total)), lf!("Node {node}", "Nodo {node}"));
        completed += 1;
        let host = Item {
            node: node.clone(),
            ct: None,
            kind: Kind::Host,
            name: node.clone(),
            problem: (!online).then(|| tr("Node is offline", "Nodo offline").into()),
        };
        let skip = !online || host.excluded(ex);
        items.push(host);
        for (&id, v) in guests.iter().filter(|(_, v)| &v[0] == node) {
            progress(
                Some((completed, total)),
                lf!("LXC {id} · {}", "LXC {id} · {}", v[2]),
            );
            completed += 1;
            let mut item = Item {
                node: node.clone(),
                ct: Some(id),
                kind: Kind::Guest("LXC".into()),
                name: format!("{id} {}", v[2]),
                problem: None,
            };
            if skip || v[3] != "running" || v[4] == "1" || item.excluded(ex) {
                item.problem = Some(if v[4] == "1" {
                    tr(
                        "LXC is a template, not an updatable guest",
                        "LXC è un template, non un guest aggiornabile",
                    )
                    .into()
                } else if v[3] != "running" {
                    lf!(
                        "LXC not running (state: {})",
                        "LXC non in esecuzione (stato: {})",
                        v[3]
                    )
                } else if !online {
                    lf!(
                        "Parent node {node} is offline",
                        "Il nodo padre {node} è offline"
                    )
                } else {
                    tr(
                        "Discovery skipped because of exclusion; reload with R after enabling",
                        "Rilevamento saltato per esclusione; premere R dopo aver riattivato",
                    )
                    .into()
                });
                items.push(item);
                continue;
            }
            match sys
                .read(node, Some(id), &["cat", "/etc/os-release"])
                .and_then(|s| os(&s))
            {
                Ok(os) => {
                    if !matches!(os.as_str(), "debian" | "ubuntu" | "alpine") {
                        item.problem = Some(lf!(
                            "OS {os} not supported (Debian, Ubuntu and Alpine only)",
                            "OS {os} non supportato (solo Debian, Ubuntu e Alpine)"
                        ))
                    }
                    item.kind = Kind::Guest(os)
                }
                Err(e) => {
                    item.problem = Some(lf!(
                        "Unable to identify LXC OS · {e:#}",
                        "Impossibile identificare OS LXC · {e:#}"
                    ));
                    items.push(item);
                    continue;
                }
            }
            let mut services = Vec::new();
            match compose::list(&sys, &item) {
                Ok(containers) => {
                    for (project, service) in containers
                        .iter()
                        .map(|s| (s.project.clone(), s.service.clone()))
                        .collect::<BTreeSet<_>>()
                    {
                        let group: Vec<_> = containers
                            .iter()
                            .filter(|s| s.project == project && s.service == service)
                            .collect();
                        let problem = if group.len() != 1 {
                            Some(lf!(
                                "{} Compose instances; only a single instance is supported",
                                "{} istanze Compose; supportata solo un'istanza",
                                group.len()
                            ))
                        } else {
                            group[0].problem()
                        };
                        services.push(Item {
                            node: node.clone(),
                            ct: Some(id),
                            name: format!("{project}/{service}"),
                            kind: Kind::Compose(project, service),
                            problem,
                        });
                    }
                }
                Err(e) => {
                    item.problem = Some(lf!(
                        "Unable to verify Docker · {e:#}",
                        "Docker non verificabile · {e:#}"
                    ))
                }
            }
            items.push(item);
            items.extend(services);
        }
    }
    progress(
        Some((completed, total)),
        tr("Inventory ready", "Inventario pronto").into(),
    );
    Ok(Inventory {
        sys,
        status: c.status,
        items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn standalone_not_degraded_cluster() {
        let s = "node\tprod-4\t1\t1";
        assert!(cluster(s, false).is_ok());
        assert!(cluster(s, true).is_err());
        assert!(cluster(&format!("cluster\tlab\t0\t1\n{s}"), true).is_err());
        assert!(cluster(&format!("cluster\tlab\t1\t2\n{s}"), true).is_err());
    }
    #[test]
    fn device_and_majority() {
        let r = "Quorate: Yes\nQuorum: 2\nTotal votes: 3\nFlags: Quorate Qdevice\n0x0001 1 A,V,NMW 192.0.2.1 (local)";
        votes(r, true).unwrap();
        assert!(votes(&r.replace("A,V", "NA,NV"), true).is_err());
        assert!(votes(&r.replace("votes: 3", "votes: 1"), false).is_err());
        assert!(votes(&r.replace("Yes", "No"), false).is_err());
    }
    #[test]
    fn detect_os() {
        assert_eq!(os("ID_LIKE=debian\nID=\"ubuntu\"").unwrap(), "ubuntu");
        assert!(os("ID_LIKE=debian").is_err())
    }
}

#[cfg(test)]
mod api_tests {
    use super::*;
    #[test]
    fn arbitrary_node_names_and_ips() {
        let raw = r#"[{"type":"cluster","name":"lab","quorate":1,"nodes":2},
        {"type":"node","name":"edge-07","ip":"192.0.2.23","local":1,"online":1},
        {"type":"node","name":"lab2","local":0,"online":0}]"#;
        let c = cluster(&json(raw, STATUS, &[]).unwrap(), true).unwrap();
        assert_eq!(c.addresses["edge-07"].to_string(), "192.0.2.23");
        assert_eq!(c.local, "edge-07");
        assert!(!c.nodes["lab2"]);
    }
}
