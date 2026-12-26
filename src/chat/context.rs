//! Admission for a profiled text model, before taking a workspace reservation.
use crate::provider::ContextBounds;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Profile {
    window_tokens: NonZeroU32,
    template_tokens: NonZeroU32,
}

impl Profile {
    pub(super) fn admit(
        &self,
        input_cap: u32,
        output: u32,
        prompt: &str,
        system: Option<&str>,
        format: Option<&serde_json::Value>,
    ) -> Result<ContextBounds, &'static str> {
        let room = self.window_tokens.get().saturating_sub(output);
        let input = input_cap.min(room);
        // shortcut: conservative byte fallback for byte-level text models until calibrated tokenizers.
        let schema_bytes = format.map_or(0, |schema| schema.to_string().len());
        let estimate = prompt.len() as u64
            + system.unwrap_or_default().len() as u64
            + schema_bytes as u64
            + u64::from(self.template_tokens.get());
        if estimate > u64::from(input) {
            return Err("budget_exceeded");
        }
        Ok(ContextBounds {
            input,
            window: input + output,
        })
    }
}
