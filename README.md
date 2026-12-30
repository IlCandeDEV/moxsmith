# Moxsmith

A Rust terminal application for reviewing and applying maintenance on Proxmox VE 9 nodes, Linux containers and Docker Compose services. Run a single binary on one coordinating node. The interface is currently in Italian.

**Experimental 0.2.0.** The offline demo, parsers, command fixtures and UI have local test coverage. Real upgrades, quorum transitions and SSH disconnections still need validation on disposable Proxmox infrastructure. Keep a recoverable backup and access to an independent console. No automated rollback is provided.

[Guida in italiano](GUIDA.md)

## Try it locally

Use stable Rust with Cargo, version 1.89 or newer. Tests also use Perl with JSON::PP. No root privileges or cluster access are needed for the demo.

```sh
cargo run --locked -- --demo
```

For a text example run `cargo run --locked -- --demo --dry-run`. Demo selections and exclusions live in memory only. Press D, Enter and E to simulate a failed service health check and inspect the skipped actions.

## Install from a GitHub Release

Builds are experimental. Use a disposable Proxmox VE 9 (amd64) environment first. From the repository's Releases page, download `moxsmith_amd64.deb` and `SHA256SUMS` from the same release. The package installs one executable and license notices and has no maintainer scripts.

From a root shell on the coordinator:

```sh
sha256sum -c SHA256SUMS && apt install ./moxsmith_amd64.deb
moxsmith --demo
moxsmith --dry-run
```

For command-line downloads, set `REPOSITORY` to the project's GitHub owner/name shown on its page. Then run:

```sh
REPOSITORY=OWNER/moxsmith
BASE="https://github.com/$REPOSITORY/releases/latest/download"
curl -fL "$BASE/moxsmith_amd64.deb" -o moxsmith_amd64.deb &&
curl -fL "$BASE/SHA256SUMS" -o SHA256SUMS &&
sha256sum -c SHA256SUMS &&
apt install ./moxsmith_amd64.deb
```

The checksum checks download integrity. It is not a separate signature or proof of authenticity. Download both files from the trusted repository. For versions starting at 0.2.0, the interactive TUI checks the public latest release on startup. If a newer stable version is available, press **U** to download the versioned `.deb` and checksum, verify the SHA-256 digest and package name/version/architecture, and review the APT upgrade. Restart Moxsmith after installation. Press Enter or Esc to skip. The check times out quickly and never prevents access to the cluster; no check is made in demo, dry-run, status or worker modes. `moxsmith --check-update` checks explicitly without installing. The built-in updater requires the official installed Debian package and refuses installation while a maintenance job holds the local lock. It does not update other nodes or guests. GitHub receives only a release lookup (and, on confirmation, asset downloads), not a cluster inventory. The checksum is not an independent signature: trust the repository and release workflow. The updater has not yet been validated against a live Debian package on Proxmox.

Alternatively, repeat the manual installation with a newer version to upgrade, including when upgrading from 0.1.0. Use `apt remove moxsmith` to uninstall. Configuration and job logs remain on the coordinator.

## Build and deploy from source

Build from this directory on Linux x86-64 compatible with the target. An executable built natively on macOS only supports the demo and help. The included GitHub workflow builds a Linux artifact on GitHub Actions and embeds its repository for release checks. To enable checks in a source build, set `MOXSMITH_RELEASE_REPOSITORY=OWNER/moxsmith` during compilation. Otherwise startup skips the check with a notice.

```sh
cargo build --locked --release
```

On the designated Proxmox node, install the resulting Linux binary as root from its build directory.

```sh
install -o root -g root -m 0755 target/release/moxsmith /usr/local/sbin/moxsmith
```

No service installation is required. Start with `moxsmith --dry-run`. Launch `moxsmith` from an interactive SSH session or the Proxmox web shell.

- The coordinator uses pvesh, pvecm, pct, OpenSSH, timeout, Perl with JSON::PP, and systemd. JSON::PP runs on the coordinator only.
- Other nodes use their standard Proxmox tools and systemd. Remote execution requires existing noninteractive root SSH access. The program uses each node's cluster-published host key when present. Otherwise it requires an already trusted SSH key. It never accepts a new key automatically.
- The program uses pct exec for guests, with no SSH daemon or agent inside the LXC. Debian and Ubuntu use APT. Alpine uses APK. Docker maintenance requires a working local Docker daemon and a modern Docker Compose plugin inside the guest.
- Store and run the binary on a trusted root-controlled path. Use one coordinator per cluster. Jobs, exclusions and locks are local to it. Do not start simultaneous maintenance from different nodes.

## Keyboard

| Key | Action |
| --- | --- |
| Up / Down, J / K | Move through nodes, guests and services |
| Space | Toggle only the focused resource |
| A / D | Select all eligible resources or only eligible Compose services. Repeat to clear |
| X | Toggle a persistent exclusion immediately. Excluding a parent protects its descendants |
| R | Reload discovery and clear the selection. Use after re-enabling a parent |
| P | Simulate the selection using cached package indexes. This screen cannot apply changes |
| Enter | Refresh selected package indexes and prepare a review. This can write package metadata |
| S | Approve the reviewed update plan once |
| Escape / Q | Go back or quit. Leaving an active job detaches the viewer |
| Page Up / Page Down, Home / End | Scroll the review or log |

## How a run works

1. Read cluster state and resources through the Proxmox API. Skip offline nodes, stopped guests, templates and exclusions. Verify quorum and any configured QDevice. A standalone node is accepted only with no Corosync configuration and exactly one local node.
2. Check guest locks, operating system, package state, free space and service health. The 512 MiB root-space threshold is only a minimum guard. Check actual disk requirements, including Docker storage and boot partitions.
3. Preview package versions and image digests. Both preview modes can contact registries. A dry run uses existing OS metadata, which may be stale or missing. Enter explicitly refreshes selected OS indexes before the single installation confirmation.
4. Save the reviewed resource identifiers and SHA-256 fingerprints privately. Recheck each target and compare its new plan to the approved plan. A changed plan requires another review. The underlying OS tools do not offer an atomic transaction spanning all targets.
5. Process Compose services, then guests, then remote hosts, then the coordinator. Stop at the first error. Earlier steps stay applied. No automatic reboot, migration, snapshot, backup check, version-tag rewrite, image pruning or volume deletion.
6. Verify health again. On hosts, verify core PVE services and dpkg. On guests, check package state, systemd where present, and Docker if installed. Report a kernel change or reboot flag for manual review.

APT runs a simulated dist-upgrade first and refuses removals. During installation it uses noninteractive mode, retains existing locally modified conffiles and requests list-only mode for needrestart. Package scripts may still restart services. Do not change distribution suites or repositories as part of this workflow. Major distribution upgrades are outside its scope.

Compose support targets running, single-instance services using registry images. It reconstructs the project directory and files from labels, verifies the service hash, resolves the existing tag, pulls only the selected service, verifies the digest and uses detached up with no dependencies, no builds and a bounded wait. Services using fixed digests, one-offs, replicas, profiles, builds, unsupported environment sources or mismatched configuration may be skipped or block review. A service without a Docker health check can only be verified as running. OS upgrades may still restart Docker or affect excluded applications indirectly.

## Exclusions and recovery

Exclusions are stored in `/etc/moxsmith/exclude`. X rewrites the normalized list. Use one key per line, for example:

```text
node/lab-3
ct/704
compose/701/webstack/frontend
```

Keep these directories owned by root with mode 0700. New files are created with mode 0600. The application creates them as needed.

| Location | Purpose |
| --- | --- |
| /etc/moxsmith | Exclusions |
| /var/lib/moxsmith | Job metadata and local lock |
| /var/log/moxsmith | One persistent log per confirmed run with Unix timestamps |

The coordinator starts a temporary systemd unit named `moxsmith-job`. Each installation step runs in a separate transient `moxsmith-step` unit on its target node. Neither unit is enabled at boot. Disconnecting the viewing terminal after launch leaves the job running. Loss of SSH **between nodes** can leave an installation running on the target while the coordinator stops. Verify its actual state before retrying.

Read the last run with `moxsmith --status`, or a specific run with `moxsmith --status JOB_ID`. For more detail use `journalctl -u moxsmith-job` on the coordinator and `journalctl -u moxsmith-step` on the affected node. Logs are retained locally until an administrator rotates them. There is no automatic replay after a reboot.

## Development

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

The test-only command recorder covers inventory, dry runs, locked guests, drift, Compose updates and failures. Terminal tests use Ratatui's in-memory backend. No live credentials are needed. The CI workflow builds and smoke-tests a Linux amd64 Debian package and writes a SHA-256 checksum. On a matching version tag (for example `v0.2.0`), or an explicitly requested publish run on the default branch, GitHub Actions creates a release after all tests and packaging succeed. Change the Cargo version and lockfile before publishing the next release. The package's neutral maintainer address is a placeholder for metadata. Use the repository issue tracker for support. Nothing is deployed to a cluster by CI.

## References

- [Proxmox VE administration guide](https://pve.proxmox.com/pve-docs/pve-admin-guide.html)
- [Proxmox API viewer](https://pve.proxmox.com/pve-docs/api-viewer/)
- [APT command reference](https://manpages.debian.org/trixie/apt/apt-get.8.en.html)
- [Docker Compose configuration](https://docs.docker.com/reference/cli/docker/compose/config/)
- [Docker Compose up](https://docs.docker.com/reference/cli/docker/compose/up/)
- [Transient systemd services](https://manpages.debian.org/trixie/systemd/systemd-run.1.en.html)

Moxsmith is an independent project. Licensed under the [MIT License](LICENSE).
