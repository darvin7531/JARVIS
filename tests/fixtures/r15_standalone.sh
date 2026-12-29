#!/usr/bin/env bash
set -euo pipefail
umask 077
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
export JARVIS_PREFIX="$work/owner space"
exe="$JARVIS_PREFIX/bin/jarvis"
root="$work/core"
old="$1"
new="$2"

# Install the previous binary first. Its data must survive both directions.
tar -xzf "$old" -C "$work"
bash "$work/$3/install.sh"
"$exe" workspace create --workspace "$root" --tool-limit 0
"$exe" memory init "$root"
"$exe" memory alias "$root" alpha station
printf '{"store":"%s","owners":[]}\n' "$root" > "$root/worker.json"
touch "$root/local-only"
tar -xzf "$new" -C "$work"
# R14 has no Core backup command. Use the verified candidate without activating it.
[[ $(readlink -- "$exe") == "../lib/jarvis/$3/jarvis" ]]
(
    cd "$work/$4"
    sha256sum --strict -c SHA256SUMS
    ./jarvis --version | grep -F "$JARVIS_REVISION"
    ./jarvis doctor "$root"
    ./jarvis backup "$root" "$work/pre-upgrade" | grep -F core_snapshot
    ./jarvis restore "$work/pre-upgrade" "$work/rehearsal" | grep -F reconciliation_required
)
[[ $(readlink -- "$exe") == "../lib/jarvis/$3/jarvis" ]]
bash "$work/$4/install.sh"
[[ $(readlink -- "$exe") == "../lib/jarvis/$4/jarvis" ]]
"$exe" --version | grep -F "$JARVIS_REVISION"
"$exe" doctor "$root"
"$exe" backup "$root" "$work/backup"
"$exe" migrate "$root"
"$exe" doctor "$root"
"$exe" memory search "$root" station retained
"$exe" restore "$work/backup" "$work/restored" | grep -F reconciliation_required
if "$exe" doctor "$work/restored"; then exit 1; fi
"$exe" budget reconcile-restore --workspace "$work/restored" --id -1 --expected 0 \
  --charge 0 --omitted-tool-calls 0 --evidence isolated-no-traffic --workers-stopped
"$exe" doctor "$work/restored"

# An invalid bundle must not replace the active executable.
printf 'damage' >> "$work/$4/jarvis"
if bash "$work/$4/install.sh"; then exit 1; fi
"$exe" --version | grep -F "$JARVIS_REVISION"
bash "$work/$4/install.sh" --activate "$3"
"$exe" memory search "$root" station retained
"$exe" worker --once --config "$root/worker.json"
bash "$work/$4/install.sh" --activate "$4"
"$exe" doctor "$root"
"$exe" setup "$work/clean"
"$exe" doctor "$work/clean"
printf 'q\n' | "$exe" center "$work/clean" > "$work/menu"
grep -q 'JARVIS' "$work/menu"

# A real populated v1 store exercises forward migration through the installed CLI.
python3 - "$exe" "$work/legacy" <<'PY'
import pathlib, sqlite3, subprocess, sys
exe, root = sys.argv[1:]
pathlib.Path(root).mkdir(mode=0o700)
path = pathlib.Path(root) / 'jarvis.sqlite3'
with sqlite3.connect(path) as db:
    db.executescript('''
        CREATE TABLE tasks (id TEXT PRIMARY KEY, version INTEGER NOT NULL, title TEXT NOT NULL);
        CREATE TABLE events (id INTEGER PRIMARY KEY, task_id TEXT NOT NULL REFERENCES tasks(id), event TEXT NOT NULL);
        CREATE TABLE evidence (task_id TEXT NOT NULL REFERENCES tasks(id), reference TEXT NOT NULL);
        INSERT INTO tasks VALUES ('old',1,'retained');
        INSERT INTO events (task_id,event) VALUES ('old','created');
        INSERT INTO evidence VALUES ('old','audit');
        PRAGMA user_version=1;
    ''')
db.close()
assert subprocess.run([exe,'doctor',root]).returncode != 0
with sqlite3.connect(path) as db:
    assert db.execute('pragma user_version').fetchone() == (1,)
db.close()
subprocess.run([exe,'migrate',root],check=True)
with sqlite3.connect(path) as db:
    assert db.execute('pragma user_version').fetchone() == (35,)
    assert db.execute('select title,event,reference from tasks,events,evidence').fetchall() == [('retained','created','audit')]
print('standalone: clean install, upgrade, rollback, restore, owner reconciliation and populated v1 -> v35 OK')
PY
