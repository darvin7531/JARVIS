use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum Verdict {
    Pass,
    Rework,
    Inconclusive,
    Blocked,
}

// Only the Core supplies these inputs. Never deserialize a verdict from a model.
pub(crate) fn readback(
    observed: &str,
    independent: Option<&str>,
    check: impl FnOnce() -> bool,
) -> Verdict {
    match independent {
        None => Verdict::Inconclusive,
        Some(actual) if actual != observed => Verdict::Rework,
        Some(_) if !check() => Verdict::Inconclusive,
        Some(_) => Verdict::Pass,
    }
}

impl Verdict {
    pub(crate) fn record(
        self,
        revision: i64,
        owner_binding: [u8; 32],
        runner: bool,
    ) -> serde_json::Value {
        let criterion = if runner {
            "runner_evidence"
        } else {
            "independent_readback"
        };
        let mut hash = Sha256::new();
        hash.update(b"jarvis observation criteria v1\0");
        hash.update(owner_binding);
        hash.update(criterion);
        let next = match self {
            Self::Pass => "complete",
            Self::Rework => "review_changed_state",
            Self::Inconclusive => "obtain_independent_evidence",
            Self::Blocked => "review_policy",
        };
        serde_json::json!({"verdict":self,"revision":revision,"criterion":criterion,
            "binding":format!("{:x}",hash.finalize()),"next":next,"level":"V0"})
    }
}
