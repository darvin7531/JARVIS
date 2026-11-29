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

    def run(loop, fail_at, errexit=True):
        count.unlink(missing_ok=True)
        shell = ['bash', '-e'] if errexit else ['bash']
        result = subprocess.run(shell + ['-o', 'pipefail', '-c', loop],
                                env=env | {'FAIL_AT': str(fail_at)}, check=False)
        return result.returncode, int(count.read_text())

    original = command.replace(' || exit', '')
    assert run(original, 1, errexit=False) == (0, 3)
    assert run(original, 1) == (1, 1)
    print('Original loop masks failure without errexit; GitHub default errexit stops it')
    for errexit in (False, True):
        for i in (1, 2, 3):
            status, calls = run(command, i, errexit)
            assert status != 0 and calls == i, (errexit, i, status, calls)
        assert run(command, 0, errexit) == (0, 3)
    print('Fixed loop fails on each failure and passes three successes, with or without errexit')
