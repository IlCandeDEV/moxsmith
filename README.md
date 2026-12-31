# Moxsmith

~ Proxmox maintenance, made simple. ~

Moxsmith is a Rust terminal application for updating Proxmox VE nodes, Linux containers (LXC) and Docker Compose services from a single interface. No agents required.

## Why

Maintaining a Proxmox cluster often means connecting to multiple nodes and containers, checking package updates and refreshing Docker images one by one. Moxsmith brings those tasks into a single, reviewable workflow, while keeping the administrator in control.

## Install

On your Proxmox VE 9 (amd64) node, open a root shell and run this command once a [release](https://github.com/IlCandeDEV/moxsmith/releases) is published:

```sh
(cd "$(mktemp -d)" && BASE=https://github.com/IlCandeDEV/moxsmith/releases/latest/download && curl -fLO "$BASE/moxsmith_amd64.deb" && curl -fLO "$BASE/SHA256SUMS" && sha256sum -c SHA256SUMS && apt install ./moxsmith_amd64.deb)
```

Then try the demo, inspect your cluster without installing updates, and open the TUI:

```sh
moxsmith --demo
moxsmith --dry-run
moxsmith
```

Use **←/→** to fold or unfold branches and **Space** to select resources. Press **U** to prepare updates, then **S** to confirm the reviewed plan. Press **I** for resource details or **G** for language settings. For requirements, upgrading and uninstalling, see the [installation guide](https://github.com/IlCandeDEV/moxsmith/wiki/Installation).

## Preview

![Moxsmith inventory in demo mode](docs/screenshots/inventory-v0.5.0.png)

*Expandable cluster tree, resource selection and blocking reasons · Demo*

![Moxsmith update review in demo mode](docs/screenshots/review-v0.5.0.png)

*Reviewed changes and explicit confirmation · Demo*

## Features

- Discover Proxmox nodes, LXC guests and running Docker Compose services in an expandable tree.
- Update Debian, Ubuntu and Alpine guests using their native package manager.
- Select resources individually, exclude services and review changes before execution.
- Follow resource-level progress, with high-contrast keyboard shortcuts and maintenance logs.
- Stop on anomalies and review failed or skipped resources.
- Check for new Moxsmith releases at startup.
- English and Italian interface, with a saved language preference.

## Documentation

[Wiki](https://github.com/IlCandeDEV/moxsmith/wiki) · [Installation](https://github.com/IlCandeDEV/moxsmith/wiki/Installation) · [Project Structure](https://github.com/IlCandeDEV/moxsmith/wiki/Project-Structure)

**Experimental:** Proxmox VE 9 (amd64). Test in a disposable environment before applying changes to a live cluster. Live upgrades have not yet been validated.

## License

[MIT](LICENSE)
