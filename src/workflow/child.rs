use super::*;

// A child establishes a fact (including a negative comparison). Only the parent
// decides whether that independently verified fact satisfies the objective.
struct Check {
    status: &'static str,
    verdict: Verdict,
    evidence: Option<Evidence>,
}

impl Check {
    fn failed(status: &'static str) -> Self {
        Self {
            status,
            verdict: Verdict::Inconclusive,
            evidence: None,
        }
    }
}

impl Workflow {
    fn check(
        &self,
        store: &SqliteStore,
        node: &Node,
        task: &str,
        claim: &WorkerClaim,
        attempt: u32,
        stores: &mut impl Iterator<Item = SqliteStore>,
    ) -> Result<Check> {
        let scope = self.scope(node)?;
        let mut call = |phase: &str| {
            let db = stores.next().ok_or(STORAGE)?;
            if self.stopped(store)? {
                return Err(UNKNOWN);
            }
            let outcome = Broker::with_approval(
                self.contract(scope),
                db,
                format!("{task}:{attempt}:{phase}"),
                task.to_owned(),
                1,
            )
            .with_claim(claim.clone())
            .execute_cancellable(&node.request, &self.cancelled);
            match outcome {
                ExecutionOutcome::Executed(Some(value)) if value.len() <= self.owner.max_bytes => {
                    Ok(Ok(value))
                }
                ExecutionOutcome::Executed(Some(_)) => Ok(Err(Check::failed("oversize"))),
                ExecutionOutcome::Executed(None) => Ok(Err(Check::failed("absent"))),
                ExecutionOutcome::NotExecuted(_) => Ok(Err(Check::failed("denied"))),
                ExecutionOutcome::Uncertain(_) => Err(UNKNOWN),
            }
        };
        let observed = match call("read")? {
            Ok(value) => value,
            Err(check) => return Ok(check),
        };
        #[cfg(test)]
        tests::after_read(task, &self.cancelled);
        let independent = match call("verify")? {
            Ok(value) => value,
            Err(check) => return Ok(check),
        };
        let verdict = verification::readback(&observed, Some(&independent), || {
            tool_policy::verify_isolated_evidence(&scope.resource, DataClass::Public, &observed)
        });
        let status = if verdict != Verdict::Pass {
            "unverified"
        } else if observed == scope.expected {
            "verified"
        } else {
            "mismatch"
        };
        Ok(Check {
            status,
            verdict,
            evidence: Evidence::capture(DataClass::Public, Some(&independent), None)?,
        })
    }

    pub(super) fn observe(
        &self,
        node: &Node,
        claim: WorkerClaim,
        mut stores: impl Iterator<Item = SqliteStore>,
    ) -> Result<()> {
        let task = self.task(&node.id);
        let mut store = stores.next().ok_or(STORAGE)?;
        let attempts = 1 + node.retries;
        if self.stopped(&store)?
            || !store
                .worker_claim_matches(&task, 1, &node.request.resource, &claim)
                .map_err(|_| STORAGE)?
            || !store
                .fresh_agent_step_with_claim(&task, 1, attempts, 1, Some(&claim))
                .map_err(|_| STORAGE)?
        {
            return Err(UNKNOWN);
        }
        for attempt in 1..=attempts {
            let check = self.check(&store, node, &task, &claim, attempt, &mut stores)?;
            if self.stopped(&store)? {
                return Err(UNKNOWN);
            }
            let verification = check.verdict.record(
                1,
                self.binding.into(),
                false,
                &[check.verdict.at(Phase::V0)],
                check.evidence.as_ref(),
            );
            let retry = check.status == "mismatch" && attempt < attempts;
            let kind = if retry {
                "workflow_retry"
            } else {
                "workflow_result"
            };
            let event = json!({
                "type":kind,
                "task":task,"attempts":attempt,"status":check.status,"verification":verification
            })
            .to_string();
            if retry {
                store
                    .append_event_at_revision(&task, 1, &event)
                    .map_err(|_| STORAGE)?;
                if !store
                    .reserve_mock_decision(
                        &task,
                        1,
                        attempt,
                        &self.cancelled,
                        self.expires,
                        Some(&claim),
                    )
                    .map_err(|_| UNKNOWN)?
                {
                    return Err(UNKNOWN);
                }
                continue;
            }
            let result = if check.verdict == Verdict::Pass {
                AgentResult::Verified
            } else {
                AgentResult::Unverified
            };
            return store
                .finish_agent_result_with_claim(
                    &task,
                    1,
                    result,
                    &event,
                    &self.cancelled,
                    self.expires,
                    Some(&claim),
                )
                .map_err(|_| UNKNOWN);
        }
        Err(UNKNOWN)
    }
}
