//! Opt-out aggregate telemetry payload schema and gated emission helper.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Minimal anonymous operational counter payload (version, OS platform, aggregate counts only).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
pub struct TelemetryBatch {
    pub schema_version: u32,
    pub client_version: String,
    pub platform: String,
    pub crash_count: u32,
    pub run_count: u32,
    pub generated_at: DateTime<Utc>,
}

impl TelemetryBatch {
    pub fn minimal(client_version: impl Into<String>, crash_count: u32, run_count: u32) -> Self {
        Self {
            schema_version: 1,
            client_version: client_version.into(),
            platform: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
            crash_count,
            run_count,
            generated_at: Utc::now(),
        }
    }
}

/// Sink abstraction for uploading telemetry batches when enabled.
pub trait TelemetrySink: Send + Sync {
    fn emit(&self, batch: &TelemetryBatch) -> Result<(), String>;
}

/// Emits telemetry only when `enabled` is true; returns `Ok(false)` cleanly when opted out.
pub fn emit_telemetry_if_enabled(
    enabled: bool,
    batch: &TelemetryBatch,
    sink: &dyn TelemetrySink,
) -> Result<bool, String> {
    if !enabled {
        return Ok(false);
    }
    sink.emit(batch)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct StubSink {
        batches: Mutex<Vec<TelemetryBatch>>,
    }

    impl TelemetrySink for StubSink {
        fn emit(&self, batch: &TelemetryBatch) -> Result<(), String> {
            self.batches.lock().unwrap().push(batch.clone());
            Ok(())
        }
    }

    #[test]
    fn telemetry_respects_opt_out_and_contains_no_target_data() {
        let sink = StubSink::default();
        let batch = TelemetryBatch::minimal("0.1.0", 0, 3);

        assert!(!emit_telemetry_if_enabled(false, &batch, &sink).unwrap());
        assert!(sink.batches.lock().unwrap().is_empty());

        assert!(emit_telemetry_if_enabled(true, &batch, &sink).unwrap());
        assert_eq!(sink.batches.lock().unwrap().len(), 1);
        let schema = schemars::schema_for!(TelemetryBatch);
        let json = serde_json::to_string(&schema).unwrap();
        assert!(json.contains("crash_count"));
        assert!(!json.contains("project_id"));
    }
}
