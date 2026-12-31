//! All cluster I/O goes through this boundary. No user-controlled shell programs.
use crate::locale::{lf, tr};
use anyhow::{Context, Result, bail, ensure};
use std::io::Write;
use std::process::{Command, Stdio};

pub fn safe_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 255
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        && !matches!(s, "." | "..")
}

pub fn clean(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub fn local(args: &[&str]) -> Result<String> {
    #[cfg(test)]
    if let Some(result) = crate::testbed::intercept(args) {
        return result;
    }
    output(args, None)
}

fn output(args: &[&str], input: Option<&str>) -> Result<String> {
    let mut child = Command::new(args[0])
        .args(&args[1..])
        .env("LC_ALL", "C")
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| lf!("Unable to start {}", "Impossibile avviare {}", args[0]))?;
    let writer = input.map(|data| {
        let mut pipe = child.stdin.take().unwrap();
        // Drain output concurrently, even for large cluster inventories.
        let bytes = data.as_bytes().to_owned();
        std::thread::spawn(move || pipe.write_all(&bytes))
    });
    let out = child.wait_with_output()?;
    if !out.status.success() {
        // Never log raw Compose output, environment values or SSH command strings.
        let e = String::from_utf8_lossy(&out.stderr);
        let reason = if e.contains("Host key verification failed") {
            tr("SSH host key not verified", "chiave SSH non verificata")
        } else if e.contains("Cannot connect to the Docker daemon")
            || e.contains("Is the docker daemon running?")
        {
            tr("Docker daemon unavailable", "Daemon Docker non disponibile")
        } else if e
            .contains("permission denied while trying to connect to the Docker daemon socket")
        {
            tr(
                "Docker socket permission denied",
                "Permesso negato sul socket Docker",
            )
        } else if e.contains("Permission denied") {
            tr("permission denied", "permesso negato")
        } else if e.contains("template parsing error") {
            tr(
                "Docker inspect template error",
                "Errore nel template Docker inspect",
            )
        } else if e.contains("Could not get lock") {
            tr("package manager busy", "gestore pacchetti occupato")
        } else if e.contains("Packages need to be removed") {
            tr("APT requires removals", "APT richiede rimozioni")
        } else if e.contains("Could not resolve") {
            tr("DNS resolution failed", "risoluzione DNS fallita")
        } else if out.status.code() == Some(124) {
            "timeout"
        } else if out.status.code() == Some(255) {
            tr(
                "SSH disconnected; check the node before retrying",
                "SSH interrotto, verificare il nodo prima di riprovare",
            )
        } else {
            tr("command failed", "comando fallito")
        };
        bail!("{}: {} ({})", args[0], reason, out.status)
    }
    if let Some(handle) = writer {
        handle
            .join()
            .map_err(|_| anyhow::anyhow!(tr("Data read failed", "Errore lettura dati")))??;
    }
    Ok(String::from_utf8(out.stdout)?)
}

// JSON::PP is included with Perl on the Proxmox coordinator. Only constant
// programs are used. Guest data is passed through stdin, never as source code.
const PERL: &str = r#"use strict; use warnings;
sub row { for(@_) {die if !defined || ref || /[\x00-\x1f\x7f]/} print join("\t",@_), "\n"; }"#;

pub fn json_records(data: &str, decode: &'static str, expr: &'static str) -> Result<String> {
    let program = format!("{PERL} my @records; {decode} for my $j (@records) {{ {expr} }}");
    output(&["perl", "-MJSON::PP", "-e", &program], Some(data)).context(tr(
        "Unrecognized Docker metadata",
        "Metadati Docker non riconosciuti",
    ))
}
pub fn json(data: &str, expression: &'static str, args: &[&str]) -> Result<String> {
    let program = format!("{PERL} my $j = decode_json(do {{local $/; <STDIN>}}); {expression}");
    let mut cmd = vec!["perl", "-MJSON::PP", "-e", &program, "--"];
    cmd.extend(args);
    output(&cmd, Some(data)).context(tr(
        "Invalid JSON or unsupported format",
        "JSON non valido o formato non supportato",
    ))
}

#[derive(Clone, Debug)]
pub struct System {
    pub local: String,
    pub addresses: std::collections::BTreeMap<String, std::net::IpAddr>,
}

impl System {
    fn call(&self, node: &str, ct: Option<u32>, args: &[&str], apply: bool) -> Result<String> {
        ensure!(
            safe_name(node),
            tr("Invalid node name", "Nome nodo non valido")
        );
        let mut cmd = Vec::new();
        if apply {
            // No --pipe: even if inter-node SSH fails, the transaction keeps
            // running under the target node's own systemd manager.
            cmd.extend([
                "systemd-run",
                "--quiet",
                "--collect",
                "--wait",
                "--service-type=exec",
                "--expand-environment=no",
                "--unit=moxsmith-step",
                "/usr/bin/env",
            ]);
        } else {
            cmd.extend(["timeout", "180", "env"]);
        }
        cmd.push("LC_ALL=C");
        let id = ct.unwrap_or_default().to_string();
        if ct.is_some() {
            cmd.extend(["pct", "exec", &id, "--", "env", "LC_ALL=C"]);
        }
        cmd.extend(args);
        let result = if node == self.local {
            local(&cmd)
        } else {
            let remote = cmd.iter().map(|s| quote(s)).collect::<Vec<_>>().join(" ");
            let peer = self
                .addresses
                .get(node)
                .map_or_else(|| node.to_owned(), ToString::to_string);
            let host_key = format!("/etc/pve/nodes/{node}/ssh_known_hosts");
            let alias = format!("HostKeyAlias={node}");
            let keyfile = format!("UserKnownHostsFile={host_key}");
            let mut ssh = vec![
                "ssh",
                "-T",
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=8",
                "-o",
                "StrictHostKeyChecking=yes",
                "-o",
                "UpdateHostKeys=no",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=3",
                "-o",
                "ForwardAgent=no",
                "-o",
                "ClearAllForwardings=yes",
                "-o",
                &alias,
            ];
            if std::path::Path::new(&host_key).try_exists()? {
                ssh.extend(["-o", &keyfile, "-o", "GlobalKnownHostsFile=none"]);
            }
            ssh.extend(["-l", "root", "--", &peer, &remote]);
            local(&ssh)
        };
        result.with_context(|| {
            format!(
                "{node}{} · {}{}",
                ct.map_or(String::new(), |id| format!("/CT {id}")),
                args[0],
                if apply {
                    tr(
                        " · check journalctl -u moxsmith-step on the node",
                        " · controllare journalctl -u moxsmith-step sul nodo",
                    )
                } else {
                    ""
                }
            )
        })
    }
    pub fn read(&self, node: &str, ct: Option<u32>, args: &[&str]) -> Result<String> {
        self.call(node, ct, args, false)
    }
    pub fn apply(&self, node: &str, ct: Option<u32>, args: &[&str]) -> Result<()> {
        self.call(node, ct, args, true).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ssh_arguments_remain_literal() {
        let value = "a'b $(echo bad) ; & |";
        assert_eq!(
            local(&["sh", "-c", &format!("printf %s {}", quote(value))]).unwrap(),
            value
        );
        assert!(!safe_name("-oBadOption"));
        assert!(!safe_name("node;cmd"));
    }
    #[test]
    fn json_fields_are_checked() {
        assert_eq!(
            json(r#"[{"name":"lab"}]"#, "row($j->[0]{name});", &[]).unwrap(),
            "lab\n"
        );
        assert!(json(r#"["a\tb"]"#, "row($j->[0]);", &[]).is_err());
    }
}
