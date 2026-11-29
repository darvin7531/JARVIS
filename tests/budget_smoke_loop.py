#!/usr/bin/env python3
"""Exercise the actual workflow loop with a failing stand-in for cargo."""
import os
from pathlib import Path
import subprocess
import tempfile

workflow = Path('.github/workflows/ollama.yml').read_text()
step = workflow.split('- name: Run budgeted real-model CLI\n', 1)[1].splitlines()[0]
command = step.strip().removeprefix('run: ')
assert ' || exit' in command

with tempfile.TemporaryDirectory() as tmp:
    cargo = Path(tmp) / 'cargo'
    cargo.write_text('''#!/bin/bash
n=0
[[ ! -f "$COUNT" ]] || read -r n < "$COUNT"
n=$((n + 1))
printf '%s\\n' "$n" > "$COUNT"
[[ "$n" != "$FAIL_AT" ]]
''')
    cargo.chmod(0o755)
    count = Path(tmp) / 'count'
    env = os.environ | {'PATH': tmp + ':' + os.environ['PATH'], 'COUNT': str(count)}

    def run(loop, fail_at):
        count.unlink(missing_ok=True)
        result = subprocess.run(['bash', '-e', '-o', 'pipefail', '-c', loop],
                                env=env | {'FAIL_AT': str(fail_at)}, check=False)
        return result.returncode, int(count.read_text())

    # Reproduce the original false green: first failure, final success.
    assert run(command.replace(' || exit', ''), 1) == (0, 3)
    print('Original loop: first failure masked by final success')
    for i in (1, 2, 3):
        status, calls = run(command, i)
        assert status != 0 and calls == i, (i, status, calls)
    assert run(command, 0) == (0, 3)
    print('Fixed loop: each failure fails immediately; three successes pass')
