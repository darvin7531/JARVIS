#!/usr/bin/env python3
"""Run only in CI: prove each pending-intent SQL fence has a failing regression."""
from pathlib import Path
import subprocess
import sys

path = Path("src/storage.rs")
original = path.read_text()
try:
    for stage in ("authorize", "take"):
        start = original.index(f"    pub fn {'authorize_mock_resume' if stage == 'authorize' else 'take_mock_checkpoint'}(")
        end = original.index("    pub fn " + ("authorize_queued_mock_resume(" if stage == "authorize" else "agent_step("), start + 1)
        for kind, table in (("tool", "tool_executions"), ("inference", "inference_budget")):
            predicate = f" AND NOT EXISTS(SELECT 1 FROM {table} WHERE pending=1)"
            section = original[start:end]
            if section.count(predicate) != 1:
                raise RuntimeError(f"expected exactly one {stage} {kind} predicate")
            mutant = original[:start] + section.replace(predicate, "", 1) + original[end:]
            path.write_text(mutant)
            name = f"storage::pending_resume_tests::{stage}_rejects_pending_{kind}_even_with_matching_snapshot"
            result = subprocess.run(["cargo", "test", "--locked", "--lib", name, "--", "--exact", "--nocapture"], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            expected = f"pending {kind} must block {'authorization' if stage == 'authorize' else 'take'}"
            print(f"{name}: exit={result.returncode}", flush=True)
            if result.returncode == 0 or expected not in result.stdout:
                print(result.stdout[-12000:], file=sys.stderr)
                raise RuntimeError(f"mutant not killed by intended assertion: {name}")
            path.write_text(original)
finally:
    path.write_text(original)
