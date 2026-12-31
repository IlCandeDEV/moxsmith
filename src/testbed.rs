//! Test-only command recorder. Every host command must match an explicit fixture.
//! The real Perl JSON parser runs, but no SSH, PVE or package command is executed.
use crate::{engine, inventory, storage::Exclusions};
use anyhow::{Result, bail};
use std::cell::RefCell;

#[derive(Default)]
struct Fixture {
    commands: Vec<String>,
    changed: bool,
    lock: bool,
    replaced: bool,
    unwell: bool,
    wrong_digest: bool,
    mixed_health: bool,
}
thread_local! {static LAB:RefCell<Option<Fixture>>=const{RefCell::new(None)};}
pub fn active() -> bool {
    LAB.with(|l| l.borrow().is_some())
}
pub fn intercept(args: &[&str]) -> Option<Result<String>> {
    LAB.with(|l| l.borrow_mut().as_mut().map(|lab| lab.reply(args)))
}
fn set(f: impl FnOnce(&mut Fixture)) {
    LAB.with(|l| f(l.borrow_mut().as_mut().unwrap()))
}
fn start() -> inventory::Inventory {
    LAB.with(|l| l.replace(Some(Fixture::default())));
    inventory::discover(&Exclusions::new()).unwrap()
}
fn writes() -> Vec<String> {
    LAB.with(|l| {
        l.borrow()
            .as_ref()
            .unwrap()
            .commands
            .iter()
            .filter(|s| s.starts_with("systemd-run"))
            .cloned()
            .collect()
    })
}
impl Fixture {
    fn reply(&mut self, a: &[&str]) -> Result<String> {
        let cmd = a.join(" ");
        self.commands.push(cmd.clone());
        let target = format!("sha256:{}", "b".repeat(64));
        let old = format!("sha256:{}", "a".repeat(64));
        if cmd.starts_with("systemd-run ") {
            if a.contains(&"up") {
                self.replaced = true;
            }
            return Ok(String::new());
        }
        let response = if a.contains(&"pveversion") {
            "pve-manager/9.2.0/test".into()
        } else if a.contains(&"/cluster/status") {
            r#"[{"type":"node","name":"lab-42","local":1,"online":1}]"#.into()
        } else if a.contains(&"/cluster/resources") {
            r#"[{"type":"lxc","vmid":301,"name":"test","node":"lab-42","status":"running"},{"type":"lxc","vmid":302,"name":"off","node":"lab-42","status":"stopped"},{"type":"qemu","vmid":501,"node":"lab-42"}]"#.into()
        } else if a.ends_with(&["cat", "/etc/os-release"]) {
            "ID=debian\n".into()
        } else if cmd.contains("docker inspect --type container") {
            let health = if self.unwell && self.replaced {
                "unhealthy"
            } else {
                "healthy"
            };
            let labels = r#"{"com.docker.compose.project":"web","com.docker.compose.service":"app","com.docker.compose.project.working_dir":"/srv/web","com.docker.compose.project.config_files":"/srv/web/docker-compose.yml","com.docker.compose.config-hash":"abc"}"#;
            // Reject the old template, as Docker does for a mixed batch.
            if self.mixed_health
                && (cmd.contains(".State.Health") || !cmd.contains("{{json .State}}"))
            {
                bail!("template parsing error: optional Health key missing");
            }
            let app = format!(
                r#"[{labels},{{"Status":"running","Health":{{"Status":"{health}"}}}},"nginx:stable","{old}","container"]"#
            );
            if self.mixed_health {
                let metrics = labels.replace("\"app\"", "\"metrics\"");
                let worker = labels.replace("\"app\"", "\"worker\"");
                format!(
                    r#"{app}
[{metrics},{{"Status":"running"}},"nginx:stable","{old}","container2"]
[{worker},{{"Status":"running","Health":{{"Status":"unhealthy"}}}},"nginx:stable","{old}","container3"]"#
                )
            } else {
                app
            }
        } else if a.ends_with(&["hostname", "-s"]) {
            "lab-42".into()
        } else if cmd.contains("pct status 301") {
            "status: running".into()
        } else if cmd.contains("pct config 301") {
            if self.lock {
                "lock: backup".into()
            } else {
                "hostname: test".into()
            }
        } else if a.contains(&"df") {
            "/dev/root 5000000 1000 4999000 1% /".into()
        } else if a.contains(&"--hash=app") {
            "app abc\n".into()
        } else if a.contains(&"compose") && a.contains(&"--format") {
            let digest = if a.contains(&"--resolve-image-digests") {
                format!("@{target}")
            } else {
                String::new()
            };
            format!(r#"{{"services":{{"app":{{"image":"nginx:stable{digest}"}}}}}}"#)
        } else if cmd.contains("docker image inspect") {
            let pulled = self
                .commands
                .iter()
                .any(|s| s.starts_with("systemd-run") && s.contains(" pull "));
            if !self.wrong_digest
                && ((a.last() == Some(&"nginx:stable") && pulled) || self.replaced)
            {
                format!("nginx@{target}")
            } else {
                format!("nginx@{old}")
            }
        } else if a.contains(&"apt-get") && a.contains(&"-s") {
            let version = if self.changed { "1.2" } else { "1.1" };
            format!(
                "1 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\nInst foo [1.0] ({version} test [amd64])"
            )
        } else if a.contains(&"sh") || a.contains(&"dpkg") || a.contains(&"--quiet") {
            String::new()
        } else {
            bail!("Unexpected test command {cmd}")
        };
        Ok(response)
    }
}

#[test]
fn discovery_reports_real_node_and_lxc_progress() {
    LAB.with(|l| l.replace(Some(Fixture::default())));
    let mut counts = Vec::new();
    let inv = inventory::discover_with_progress(&Exclusions::new(), |count, _| {
        if let Some(count) = count {
            counts.push(count);
        }
    })
    .unwrap();
    // One node, two LXC entries (one stopped), one discovered Compose service.
    assert_eq!(inv.items.len(), 4);
    assert_eq!(
        inv.items
            .iter()
            .find(|i| i.key() == "ct/302")
            .unwrap()
            .problem
            .as_deref(),
        Some("LXC not running (state: stopped)")
    );
    assert_eq!(counts, [(0, 3), (1, 3), (2, 3), (3, 3)]);
    assert!(writes().is_empty());
}

#[test]
fn discovery_accepts_mixed_healthcheck_services() {
    LAB.with(|l| {
        l.replace(Some(Fixture {
            mixed_health: true,
            ..Fixture::default()
        }))
    });
    let inv = inventory::discover(&Exclusions::new()).unwrap();
    let item = |key| inv.items.iter().find(|i| i.key() == key).unwrap();
    assert!(item("ct/301").problem.is_none());
    assert!(item("compose/301/web/app").problem.is_none());
    assert!(item("compose/301/web/metrics").problem.is_none());
    assert_eq!(
        item("compose/301/web/worker").problem.as_deref(),
        Some("Container health check: unhealthy")
    );
    assert!(writes().is_empty());
}

#[test]
fn discovery_and_dry_run_never_apply() {
    let inv = start();
    assert_eq!(inv.items.len(), 4);
    assert_eq!(inv.items[0].key(), "node/lab-42");
    let keys = inv.items[1..3].iter().map(inventory::Item::key).collect();
    let steps = engine::plan(&inv, &keys, &Exclusions::new(), false, false, drop).unwrap();
    assert_eq!(steps[0].key, "compose/301/web/app");
    assert!(steps.iter().all(|s| s.changed));
    assert!(writes().is_empty());
    set(|l| {
        assert!(!l.commands.iter().any(|s| s.contains("exec 302")
            || s.contains("apt-get update")
            || s.contains(" pull ")))
    });
}
#[test]
fn guest_revalidated_and_guarded() {
    let inv = start();
    let ct = &inv.items[1];
    let hash = engine::inspect(&inv.sys, ct, false, &Exclusions::new())
        .unwrap()
        .fingerprint();
    set(|l| l.changed = true);
    assert!(engine::apply(&inv.sys, ct, &hash).is_err());
    set(|l| {
        l.changed = false;
        l.lock = true
    });
    assert!(engine::apply(&inv.sys, ct, &hash).is_err());
    assert!(writes().is_empty());
    set(|l| l.lock = false);
    engine::apply(&inv.sys, ct, &hash).unwrap();
    let c = writes();
    assert_eq!(c.len(), 1);
    assert!(
        c[0].contains("pct exec 301 --")
            && c[0].contains("apt-get -y --no-remove")
            && c[0].contains("--wait")
    );
}
#[test]
fn selected_service_only_and_health() {
    let inv = start();
    let web = &inv.items[2];
    let hash = engine::inspect(&inv.sys, web, false, &Exclusions::new())
        .unwrap()
        .fingerprint();
    engine::apply(&inv.sys, web, &hash).unwrap();
    let c = writes();
    assert_eq!(c.len(), 2);
    assert!(c[0].ends_with("pull --policy always app"));
    assert!(
        c[1].contains("up -d --no-deps --no-build --pull never --wait") && c[1].ends_with(" app")
    );
    set(|l| {
        l.replaced = false;
        l.unwell = true;
    });
    assert!(engine::apply(&inv.sys, web, &hash).is_err());
    assert_eq!(writes().len(), 4);
}
#[test]
fn tag_drift_blocks_recreation() {
    let inv = start();
    let web = &inv.items[2];
    let hash = engine::inspect(&inv.sys, web, false, &Exclusions::new())
        .unwrap()
        .fingerprint();
    set(|l| l.wrong_digest = true);
    assert!(engine::apply(&inv.sys, web, &hash).is_err());
    assert_eq!(writes().len(), 1);
}
