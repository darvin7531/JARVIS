# Run one offline Core with Docker Compose

Use a trusted Linux x86-64 Docker Engine with local volumes, BuildKit and Compose v2 supporting `up --wait`. No SSH, ports, network, model, credentials or desktop session are needed at runtime. Administer the daemon through `compose exec`. Docker administrators and processes sharing the Core UID are trusted; this is not a boundary for untrusted tools.

For a browser and cloud chat, use the [web deployment](R16.md) instead of the offline installation below. Both use the same release build.

## Build on a small server

For a temporary **4 GB RAM / 40 GB disk / 2–4 vCPU** machine, use a fresh Ubuntu 24.04 x86-64 checkout under an unprivileged user. The full build compiles the release CLI and daemon (including the screen renderer), the default listener and the speaker sequentially. It fetches build dependencies, not models. No GPU, display, Docker, credentials for inference or production workspace are needed. Do not copy your real workspace to a borrowed server.

Install build prerequisites once with administrator approval:

```bash
sudo apt-get update
sudo apt-get install -y --no-install-recommends git ca-certificates curl build-essential cmake ninja-build libssl-dev nlohmann-json3-dev
```

Install [rustup](https://rustup.rs/) as the build user if absent. In the repository root, `rust-toolchain.toml` selects Rust 1.89.0. Check available disk and memory before starting. Avoid parallel builds and stop other memory-intensive work first.

```bash
free -h
df -h . "$HOME"
bash scripts/build-full.sh
```

The script uses committed `HEAD` only. It limits Cargo and Ninja to one job each, but does not impose a cgroup cap. To enforce a cap on a host with a delegated systemd user manager, use this **instead** of the last command:

```bash
systemd-run --user --wait --pipe --collect --working-directory="$PWD" \
  -p MemoryMax=3G -p MemorySwapMax=0 -p CPUQuota=200% \
  --setenv=PATH="$PATH" /bin/bash scripts/build-full.sh
```

Save `dist/<commit>/` before returning the machine. The directory is published only on success and a repeat build will not overwrite it. Check the revision against your trusted checkout. After transfer, run `sha256sum --strict -c SHA256SUMS` inside that directory to detect corruption. Checksums supplied by a borrowed machine do not establish its trustworthiness.

- `jarvis-linux-x86_64-<commit>.tar.gz`: [standalone Core](R15.md). For Compose, use its extracted `jarvis-linux-x86_64-<commit>` directory instead of `target/release` as the build context below.
- `jarvis-speech-linux-x86_64-<commit>.tar.gz`: optional desktop `bin/`, `lib/` and `share/` trees, including native notices. Extract into a fresh staging directory and copy those trees together to a private desktop workspace without replacing local customizations. Install [models and configure voice](R13.md) separately. The web installer also uses these helpers.
- `jarvis-web-<commit>.tar.gz`, `compose.yaml`, `start.sh`: [browser gateway and installer](R16.md). Keep all three archives together. The release includes no third-party STT adapters, model weights or personal data.

## Install once

On the build machine, use a clean checkout and its matching `target/release/jarvis` (Ubuntu 24.04 x86-64, Rust 1.89.0, `cargo build --release --locked`). Run from the repository root in Bash with `set -eo pipefail`; stop on any error. Give every build a distinct tag and keep the previous image. The build context admits only `jarvis`; fetching the pinned Ubuntu base requires a registry or a populated cache.

```bash
revision=$(git rev-parse HEAD)
export JARVIS_IMAGE=jarvis-core:$revision
docker build --network=none -t "$JARVIS_IMAGE" -f deploy/server/Dockerfile target/release
```

For an offline server, transfer `docker image save` output and the matching `deploy/server/compose.yaml` through a trusted channel, verify their provenance and use `docker image load`. Set `JARVIS_IMAGE` to the exact loaded tag. Keep the same project name for each subsequent invocation: it selects the `jarvis_state` volume.

```bash
compose() { docker compose --env-file /dev/null -p jarvis -f deploy/server/compose.yaml "$@"; }
workspace=/data/private/core
socket=/run/jarvis/core.sock
compose config --quiet
compose run --rm -T core setup "$workspace"
compose run --rm -T core doctor "$workspace"
compose up -d --wait --wait-timeout 45 core
compose exec -T core jarvis client --socket "$socket" ping
compose exec -T core jarvis client --socket "$socket" status
```

`setup` requires an absent workspace. Docker seeds the private parent from the image when the volume is empty. The service runs as `10001:10001` with no capabilities, privilege escalation or writable image filesystem. `/data/private/core` (0700) contains the task database, memory, `local-only` and `worker.json` (0600). The default owner list is empty and the tool budget is zero. Keep a single daemon on the volume; do not scale it, delete the volume or rerun setup on restart.

`ping` succeeds silently. `healthy` means that the Unix socket answered, not that any task completed. The socket lives on a private tmpfs, so even a killed container starts with a fresh socket. To investigate a failed check use `compose ps -a` and `compose logs --tail 30 core` privately. Docker restarts an exited process unless explicitly stopped; a failed health check alone does not restart it. For offline checks stop clients and `compose stop core` before `doctor`. Reconcile uncertain work before resuming; never infer completion or replay from a restart.

## Keep secrets out

Use a clean Docker client profile without proxy credentials or automatic environment injection. Do not mount home directories, the Docker socket, host credentials or a secret store. Do not put credentials in the image, Compose files, environment, arguments, worker plans, notes or logs. This profile has no credential consumer. Keep any [Core secret store](secret-store.md) separate and offline; provisioning uses non-terminal stdin and rotation requires a fresh reference. Protect the volume, backups, logs, swap and host crash dumps as sensitive plaintext. File modes are not encryption.

## Change versions without rolling back data

Stage the new image first. Record the running tag, image ID and matching Compose file outside the volume. Stop all clients, workers and dispatched work; retain exclusive access. With the **current** image selected, take a cold archive to private storage outside the checkout. Use a new protected directory on each run.

```bash
previous=$JARVIS_IMAGE
compose stop core
umask 077
backup=$(mktemp -d "$HOME/jarvis-backup.XXXXXXXX")
compose run --rm -T --entrypoint tar core -C /data/private -cf - core > "$backup/cold.tar"
tar -tf "$backup/cold.tar" | grep -Fx core/worker.json
```

Check the archive and protect it off-host before changing anything. With the R15 CLI also take a Core task snapshot for guarded recovery, separate from the cold copy (which includes memory and configuration). For the upgrade from `ab1c5bd`, use the new image for this step; that older binary has no `doctor` or `backup`. Set `next` to the staged tag first.

```bash
export JARVIS_IMAGE=${next:?Set next to the new local tag}
compose run --rm -T core doctor "$workspace"
snapshot=snapshot-${backup##*/}
compose run --rm -T core backup "$workspace" "/data/private/$snapshot"
compose run --rm -T --entrypoint tar core -C /data/private -cf - "$snapshot" > "$backup/tasks.tar"
tar -tf "$backup/tasks.tar" | grep -Fx "$snapshot/jarvis.sqlite3"
compose up -d --wait --wait-timeout 45 core
compose exec -T core jarvis client --socket "$socket" ping
```

Check `compose exec -T core jarvis client --socket "$socket" status` and known records before returning access. For a compatible rollback, stop clients and workers again, preserve any new state and select the retained image with its matching Compose file. Keep the **same volume**:

```bash
compose stop core
export JARVIS_IMAGE=${previous:?Set previous to the retained tag}
compose up -d --wait --wait-timeout 45 core
compose exec -T core jarvis client --socket "$socket" ping
```

If compatibility is unknown, `doctor` fails or migration is required, stay stopped. Never downgrade a schema by hand or unpack an old archive over live data. A cold copy can revive old approvals, omit charges or resurrect deleted notes. Quarantine it. Use `restore SNAPSHOT NEW_ROOT` only on a Core task snapshot and an absent destination, then [reconcile omitted work and quarantined tasks](REFERENCE.md#trusted-owner-recovery-command) with independent evidence before considering any restart. A task snapshot does not recover worker configuration or memory.

The GitHub-hosted Ubuntu fixture `bash tests/fixtures/r15_server.sh` uses the release binary and `target/previous/jarvis` from `ab1c5bd`. It compares the running binaries, checks isolation and health, and reads back public memory written on both sides of the upgrade after an interrupted restart and a compatible binary rollback. Only its disposable Compose project is removed with its volume.
