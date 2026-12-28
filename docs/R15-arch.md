# Run JARVIS as an Arch Linux user service

The x86_64 package installs `/usr/bin/jarvis` and `/usr/lib/systemd/user/jarvis.service`. It creates no accounts, starts no services and includes no models. Use a trusted desktop account with an active systemd user manager. Only `pacman` needs root.

## Build and install

Use `base-devel` and a trusted `target/release/jarvis` from the same checkout (Ubuntu 24.04 x86_64, Rust 1.89.0, `cargo build --release --locked`). Verify its provenance before packaging: `makepkg -g` records the local inputs, not their origin. From the repository root, stage a fresh copy as an ordinary user:

```bash
set -euo pipefail
stage=$(mktemp -d "$HOME/jarvis-pkg.XXXXXXXX")
cp deploy/arch/{PKGBUILD,jarvis.service} target/release/jarvis "$stage/"
(
    cd "$stage"
    makepkg -g >> PKGBUILD
    makepkg --noconfirm
)
sudo pacman -U "$stage/jarvis-0.1.0-2-x86_64.pkg.tar.zst"
systemctl --user daemon-reload
```

Keep the package and matching revision for rollback. Assign a new `pkgrel` for another build of the same upstream version.

## First start and health

Use a trusted home directory. The unit expects a **new** workspace at the fixed path below, even if `XDG_STATE_HOME` is customized. Run `setup` once; it creates private state (0700), `worker.json` (0600) with no owners, memory, local-only mode and a zero tool budget.

```bash
root=$HOME/.local/state/jarvis
socket=${XDG_RUNTIME_DIR:?}/jarvis/daemon.sock
mkdir -p -m 700 "$HOME/.local/state"
jarvis setup "$root"
jarvis doctor "$root"
systemctl --user start jarvis.service
systemctl --user is-active jarvis.service
timeout 10 bash -c 'until jarvis client --socket "$1" ping 2>/dev/null; do sleep .1; done' _ "$socket"
jarvis client --socket "$socket" status
```

`ping` exits silently with status 0 once the daemon is ready. `Type=exec` confirms process launch only, so the example waits up to ten seconds for a response. Inspect `journalctl --user -u jarvis.service -n 30` privately on failure. The unit is manual; start it again after login as needed. Do not run a second daemon against this workspace. The service uses a private runtime directory and blocks privilege elevation. Processes with the same UID can still read state and issue requests. Keep untrusted tools, secrets and credentials out of the account, service environment, arguments and logs.

```bash
systemctl --user stop jarvis.service
test ! -e "$socket"
jarvis doctor "$root"
```

A clean stop removes the socket. The runtime directory is preserved so a crash cannot silently discard a stale socket on restart. If the socket remains, confirm that no daemon, worker or dispatched work is running, inspect the path and reconcile uncertain effects before removing just the stale socket. Never automate this cleanup.

## Upgrade or roll back the binary

1. Retain the old package. Stop clients and the service, wait for workers to exit and keep exclusive access. Preserve a private cold copy of the entire workspace, including configuration and memory. With R15 also run `jarvis backup "$root" /absolute/private/new-snapshot` for a separate task snapshot. `ab1c5bd` lacks `backup`, `doctor` and `setup`.
2. Use `sudo pacman -U /absolute/path/to/package.pkg.tar.zst` with the new package, or the retained package for a **compatible** downgrade. Keep the same workspace. Run `systemctl --user daemon-reload`, then `jarvis doctor "$root"` when supported. Do not rerun `setup`.
3. If checks pass and the schema is compatible, repeat start, ping and status above. Verify known records. If compatibility is uncertain or checks fail, stay stopped. Never overwrite live state with an old copy: this can lose charges or revive approvals. Follow [owner recovery](../README.md#trusted-owner-recovery-command) before resuming.

To uninstall, stop the service first, then run `sudo pacman -R jarvis` and `systemctl --user daemon-reload`. The workspace remains in your home directory.

## CI check

On a GitHub-hosted Ubuntu 24.04 runner with Docker, `target/release/jarvis` and `target/previous/jarvis` (from `ab1c5bd`), run `bash tests/fixtures/r15_arch.sh` from the repository root. The fixture uses a digest-pinned Arch `base-devel` image with networking disabled and read-only input mounts. It packages the two binaries as `0.1.0-2` and `0.1.0-1`, checks the installed unit with `systemd-analyze --user verify`, exercises ping and SIGTERM directly as an unprivileged user, checks memory across upgrade and downgrade, then uninstalls. `tests/fixtures/r15_systemd.sh` exercises the same unit in a separate user manager on an ephemeral Ubuntu VM. The Arch container does not boot systemd.
