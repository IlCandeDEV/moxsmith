use crate::locale::{lf, tr};
use crate::{
    inventory::{Item, Kind},
    system::{System, json, safe_name},
};
use anyhow::{Context, Result, bail, ensure};

// Only inspect containers with Compose labels. Empty output means Docker is
// absent or there are no Compose projects. A failed daemon is a distinct error.
// Docker may omit State.Health entirely, and an optional lookup in a Go
// template can fail for a mixed batch. Decode State as JSON instead.
const INSPECT: &str = r#"set -eu
command -v docker >/dev/null 2>&1 || exit 0
ids=$(docker ps -aq --filter label=com.docker.compose.project)
[ -n "$ids" ] || exit 0
docker inspect --type container --format '[{{json .Config.Labels}},{{json .State}},{{json .Config.Image}},{{json .Image}},{{json .Id}}]' $ids"#;

const LABELS: &str = r#"
    my ($l,$state,$image,$imageid,$id)=@$j;
    die unless ref($l) eq 'HASH' && ref($state) eq 'HASH';
    my $status=$state->{Status};
    my $health='none';
    if (defined $state->{Health}) {
        die unless ref($state->{Health}) eq 'HASH';
        $health=$state->{Health}->{Status};
        die unless defined($health) && !ref($health) && length($health) && $health ne 'none';
    }
    sub attr {return $_[0]->{"com.docker.compose.".$_[1]}//''}
    row((map {attr($l,$_)} qw(project service project.working_dir project.config_files config-hash oneoff project.environment_file)),
        $status,$health,$image,$imageid,$id);
"#;

#[derive(Clone, Debug)]
pub struct Container {
    pub project: String,
    pub service: String,
    dir: String,
    files: String,
    hash: String,
    oneoff: bool,
    env_file: String,
    status: String,
    health: String,
    image: String,
    image_id: String,
    id: String,
}

fn path(s: &str) -> bool {
    s.starts_with('/') && !s.split('/').any(|p| p == "..") && !s.chars().any(char::is_control)
}
fn digest(s: &str) -> bool {
    s.strip_prefix("sha256:")
        .is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
}

impl Container {
    pub fn problem(&self) -> Option<String> {
        // Keep the exact same eligibility checks, but distinguish the observed
        // container state and the missing metadata. Never expose env values or paths.
        let reason = if self.status != "running" {
            lf!(
                "Container not running (state: {})",
                "Container non in esecuzione (stato: {})",
                self.status
            )
        } else if !matches!(self.health.as_str(), "healthy" | "none") {
            lf!(
                "Container health check: {}",
                "Healthcheck container: {}",
                self.health
            )
        } else if self.oneoff {
            tr("One-off Compose container", "Container Compose one-off").into()
        } else if self.image.contains('@') {
            tr(
                "Image pinned to a digest; intentionally not updated",
                "Immagine fissata a un digest; aggiornamento escluso",
            )
            .into()
        } else if !path(&self.dir) {
            tr(
                "Compose working directory missing or not absolute",
                "Directory di lavoro Compose assente o non assoluta",
            )
            .into()
        } else if !self.files.split(',').all(path) {
            tr(
                "Compose configuration file path missing or invalid",
                "Percorso file di configurazione Compose assente o non valido",
            )
            .into()
        } else if self.hash.is_empty() {
            tr(
                "Compose configuration hash missing",
                "Hash configurazione Compose assente",
            )
            .into()
        } else if !self.env_file.is_empty() && !self.env_file.split(',').all(path) {
            tr(
                "Compose env-file path cannot be reproduced safely",
                "Percorso env-file Compose non riproducibile in sicurezza",
            )
            .into()
        } else {
            return None;
        };
        Some(reason)
    }
    fn cmd<'a>(&'a self, args: &[&'a str]) -> Vec<&'a str> {
        let mut v = vec![
            "docker",
            "compose",
            "--project-directory",
            &self.dir,
            "-p",
            &self.project,
        ];
        for f in self.files.split(',') {
            v.extend(["-f", f])
        }
        if !self.env_file.is_empty() {
            for f in self.env_file.split(',') {
                v.extend(["--env-file", f])
            }
        }
        v.extend(args);
        v
    }
}

// Each inspect record is one JSON array. State is read only to extract status
// and the optional health status; no health-check output or other label values
// are written to logs or returned to the TUI.
const DECODE_RECORDS: &str = r#"
    while(my $line=<STDIN>){
        my $record=decode_json($line);
        die unless ref($record) eq 'ARRAY' && @$record==5;
        push @records,$record;
    }
"#;

fn parse(raw: &str) -> Result<Vec<Container>> {
    if raw.trim().is_empty() {
        return Ok(vec![]);
    }
    let rows = crate::system::json_records(raw, DECODE_RECORDS, LABELS)?;
    rows.lines()
        .map(|line| {
            let v = line.split('\t').collect::<Vec<_>>();
            ensure!(
                v.len() == 12 && safe_name(v[0]) && safe_name(v[1]) && digest(v[10]),
                tr("Invalid Docker labels", "Etichette Docker non valide")
            );
            Ok(Container {
                project: v[0].into(),
                service: v[1].into(),
                dir: v[2].into(),
                files: v[3].into(),
                hash: v[4].into(),
                oneoff: v[5].eq_ignore_ascii_case("true"),
                env_file: v[6].into(),
                status: v[7].into(),
                health: v[8].into(),
                image: v[9].into(),
                image_id: v[10].into(),
                id: v[11].into(),
            })
        })
        .collect()
}

pub fn list(sys: &System, item: &Item) -> Result<Vec<Container>> {
    ensure!(
        item.ct.is_some(),
        tr("Docker only in LXC", "Docker solo negli LXC")
    );
    parse(&sys.read(&item.node, item.ct, &["sh", "-c", INSPECT])?)
}

fn find(sys: &System, item: &Item) -> Result<Container> {
    let Kind::Compose(p, s) = &item.kind else {
        bail!(tr("Service missing", "Servizio mancante"))
    };
    let mut group = list(sys, item)?
        .into_iter()
        .filter(|c| c.project == *p && c.service == *s);
    let c = group
        .next()
        .context(tr("Service disappeared", "Servizio scomparso"))?;
    ensure!(
        group.next().is_none(),
        tr("Service has multiple instances", "Servizio con più istanze")
    );
    if let Some(reason) = c.problem() {
        bail!("{reason}")
    }
    Ok(c)
}

fn resolved(data: &str, service: &str) -> Result<String> {
    let s = json(
        data,
        r#"
        my $v=$j->{services}{$ARGV[0]};
        die if !$v || exists $v->{build} || exists $v->{profiles} || exists $v->{provider};
        die if ($v->{pull_policy}//'') eq 'never';
        row($v->{image});"#,
        &[service],
    )
    .context(tr(
        "Unsupported service (build, profile, pull_policy or image)",
        "Servizio non supportato (build, profilo, pull_policy o immagine)",
    ))?;
    Ok(s.trim().to_owned())
}

fn check_config(sys: &System, item: &Item, c: &Container) -> Result<()> {
    let run = |args: &[&str]| sys.read(&item.node, item.ct, &c.cmd(args));
    run(&["config", "--quiet"]).context(tr("Compose validation", "Validazione Compose"))?;
    let hash = run(&["config", &format!("--hash={}", c.service)])?;
    ensure!(
        hash.lines().any(|line| line
            .split_whitespace()
            .eq([c.service.as_str(), c.hash.as_str()])),
        tr(
            "Compose hash differs from running container",
            "Hash Compose diverso dal container in esecuzione"
        )
    );
    let config = run(&["config", "--format", "json", &c.service])?;
    ensure!(
        resolved(&config, &c.service)? == c.image,
        tr(
            "Image differs from active configuration",
            "Immagine diversa dalla configurazione attiva"
        )
    );
    Ok(())
}

fn matches_image(sys: &System, item: &Item, reference: &str, expected: &str) -> Result<bool> {
    let ids = sys.read(
        &item.node,
        item.ct,
        &[
            "docker",
            "image",
            "inspect",
            "--format",
            "{{range .RepoDigests}}{{println .}}{{end}}",
            reference,
        ],
    )?;
    Ok(ids
        .lines()
        .any(|v| v.rsplit_once('@').is_some_and(|(_, d)| d == expected)))
}

pub fn check(sys: &System, item: &Item) -> Result<(String, String, String, bool)> {
    let c = find(sys, item)?;
    check_config(sys, item, &c)?;
    let config = sys.read(
        &item.node,
        item.ct,
        &c.cmd(&[
            "config",
            "--format",
            "json",
            "--resolve-image-digests",
            &c.service,
        ]),
    )?;
    let image = resolved(&config, &c.service)?;
    let (_, expected) = image.rsplit_once('@').context(tr(
        "Registry has no verifiable digest",
        "Registry senza digest verificabile",
    ))?;
    ensure!(digest(expected), tr("Invalid digest", "Digest non valido"));
    let changed = !matches_image(sys, item, &c.image_id, expected)?;
    let detail = format!(
        "{} · {} · {}",
        c.image,
        &expected[..19],
        if c.health == "none" {
            "verify running state"
        } else {
            "healthcheck"
        }
    );
    let detail_it = format!(
        "{} · {} · {}",
        c.image,
        &expected[..19],
        if c.health == "none" {
            "verifica stato running"
        } else {
            "healthcheck"
        }
    );
    Ok((
        detail,
        detail_it,
        format!("{} {} {} {}", expected, c.id, c.hash, c.image),
        changed,
    ))
}

pub fn update(
    sys: &System,
    item: &Item,
    proof: &str,
    guard: impl Fn() -> Result<()>,
) -> Result<()> {
    let c = find(sys, item)?;
    let expected = proof
        .split_whitespace()
        .next()
        .context(tr("Digest missing", "Digest mancante"))?;
    ensure!(
        proof == format!("{} {} {} {}", expected, c.id, c.hash, c.image) && digest(expected),
        tr("Service changed", "Servizio modificato")
    );
    sys.apply(
        &item.node,
        item.ct,
        &c.cmd(&["pull", "--policy", "always", &c.service]),
    )
    .context("Pull")?;
    ensure!(
        matches_image(sys, item, &c.image, expected)?,
        tr(
            "Digest differs from plan; no recreation",
            "Digest diverso dal piano, nessuna ricreazione"
        )
    );
    guard()?;
    ensure!(
        find(sys, item)?.id == c.id,
        tr(
            "Container changed during pull",
            "Il container è cambiato durante il pull"
        )
    );
    check_config(sys, item, &c)?;
    sys.apply(
        &item.node,
        item.ct,
        &c.cmd(&[
            "up",
            "-d",
            "--no-deps",
            "--no-build",
            "--pull",
            "never",
            "--wait",
            "--wait-timeout",
            "120",
            &c.service,
        ]),
    )
    .context(tr(
        "Compose recreation or health check",
        "Ricreazione o healthcheck Compose",
    ))?;
    std::thread::sleep(std::time::Duration::from_secs(3));
    let after = find(sys, item)?;
    ensure!(
        matches_image(sys, item, &after.image_id, expected)? && after.hash == c.hash,
        tr(
            "Image or configuration verification failed",
            "Verifica immagine o configurazione fallita"
        )
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn labels_and_pins() {
        let text = format!(
            r#"[{{"com.docker.compose.project":"web","com.docker.compose.service":"app","com.docker.compose.project.working_dir":"/srv/my app","com.docker.compose.project.config_files":"/srv/my app/a.yml,/b.yml","com.docker.compose.config-hash":"abc"}},{{"Status":"running","Health":{{"Status":"healthy"}}}},"my/app:1","sha256:{}","id"]"#,
            "a".repeat(64)
        );
        let c = parse(&text).unwrap().remove(0);
        assert!(c.problem().is_none());
        assert_eq!(c.cmd(&["up"]).iter().filter(|s| **s == "-f").count(), 2);
        for bad in ["stopped", "unhealthy", "@sha256:"] {
            let s = text
                .replace("running", if bad == "stopped" { bad } else { "running" })
                .replace("healthy", if bad == "unhealthy" { bad } else { "healthy" })
                .replace(
                    ":1\"",
                    if bad.starts_with('@') {
                        "@sha256:1\""
                    } else {
                        ":1\""
                    },
                );
            assert!(parse(&s).unwrap()[0].problem().is_some())
        }
    }
    // A real inspect batch can contain a mix of containers with and without
    // State.Health. Only present, valid health-check results affect eligibility.
    fn inspect_record(service: &str, state: &str) -> String {
        format!(
            r#"[{{"com.docker.compose.project":"demo","com.docker.compose.service":"{service}","com.docker.compose.project.working_dir":"/srv/demo","com.docker.compose.project.config_files":"/srv/demo/compose.yaml","com.docker.compose.config-hash":"abc"}},{state},"demo:stable","sha256:{}","{service}-id"]"#,
            "a".repeat(64)
        )
    }

    #[test]
    fn mixed_healthcheck_inventory() {
        assert!(!INSPECT.contains(".State.Health"));
        assert!(INSPECT.contains("{{json .State}}"));
        let batch = [
            inspect_record("app", r#"{"Status":"running","Health":{"Status":"healthy","Log":[{"Output":"private check output"}]}}"#),
            inspect_record("metrics", r#"{"Status":"running"}"#),
            inspect_record("cache", r#"{"Status":"running","Health":null}"#),
            inspect_record("worker", r#"{"Status":"running","Health":{"Status":"unhealthy"}}"#),
            inspect_record("stopped", r#"{"Status":"exited"}"#),
        ].join("\n");
        let containers = parse(&batch).unwrap();
        assert_eq!(containers.len(), 5);
        assert!(containers[..3].iter().all(|c| c.problem().is_none()));
        assert_eq!(containers[1].health, "none");
        assert_eq!(containers[2].health, "none");
        assert_eq!(
            containers[3].problem().as_deref(),
            Some("Container health check: unhealthy")
        );
        assert_eq!(
            containers[4].problem().as_deref(),
            Some("Container not running (state: exited)")
        );
        assert!(!format!("{containers:?}").contains("private check output"));
    }

    #[test]
    fn malformed_present_health_is_not_treated_as_missing() {
        for state in [
            r#"{"Status":"running","Health":{}}"#,
            r#"{"Status":"running","Health":"healthy"}"#,
            r#"{"Status":"running","Health":{"Status":null}}"#,
            r#"{"Status":"running","Health":{"Status":"none"}}"#,
        ] {
            assert!(parse(&inspect_record("app", state)).is_err());
        }
    }

    #[test]
    fn explains_distinct_compose_blockers() {
        let c = Container {
            project: "demo".into(),
            service: "app".into(),
            dir: "/srv/demo".into(),
            files: "/srv/demo/compose.yaml".into(),
            hash: "abc".into(),
            oneoff: false,
            env_file: "".into(),
            status: "running".into(),
            health: "healthy".into(),
            image: "demo:latest".into(),
            image_id: format!("sha256:{}", "a".repeat(64)),
            id: "demo-id".into(),
        };
        let mut bad = c.clone();
        bad.status = "exited".into();
        assert_eq!(
            bad.problem().as_deref(),
            Some("Container not running (state: exited)")
        );
        let mut bad = c.clone();
        bad.health = "starting".into();
        assert_eq!(
            bad.problem().as_deref(),
            Some("Container health check: starting")
        );
        let mut bad = c.clone();
        bad.hash.clear();
        assert_eq!(
            bad.problem().as_deref(),
            Some("Compose configuration hash missing")
        );
        let mut bad = c.clone();
        bad.image = format!("demo@{}", c.image_id);
        assert!(bad.problem().unwrap().contains("pinned to a digest"));
        let mut bad = c.clone();
        bad.env_file = "relative-private.env".into();
        let reason = bad.problem().unwrap();
        assert!(reason.contains("env-file path"));
        assert!(!reason.contains("relative-private.env"));
        assert!(c.problem().is_none());
    }

    #[test]
    fn local_build_blocked() {
        assert!(
            resolved(
                r#"{"services":{"web":{"build":{},"image":"local"}}}"#,
                "web"
            )
            .is_err()
        );
        assert_eq!(
            resolved(r#"{"services":{"web":{"image":"web:1"}}}"#, "web").unwrap(),
            "web:1"
        );
    }
}
