//! Shared API state, SSE backpressure state, metrics counters, and structured error mapping.

use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use rand::RngCore;
use serde_json::json;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use t3rnel_power_testing_bus::Bus;
use t3rnel_power_testing_core::{CryptoError, EngineConfig, ProjectId, RunId};
use t3rnel_power_testing_host::ports::OperatorInbox;
use t3rnel_power_testing_store::{Store, StoreError};
use tokio::sync::{RwLock, Semaphore};

const MAX_SSE_CONNECTIONS: usize = 32;

#[async_trait::async_trait]
pub trait RunLauncher: Send + Sync {
    async fn launch(&self, run_id: RunId, project_id: ProjectId) -> anyhow::Result<()>;
}

#[derive(Default)]
pub struct ApiMetrics {
    pub requests_total: AtomicU64,
    pub requests_auth_denied: AtomicU64,
    pub requests_forbidden: AtomicU64,
    pub requests_server_error: AtomicU64,
    pub sse_connections_active: Arc<AtomicU64>,
    pub sse_connections_rejected: AtomicU64,
}

#[derive(Clone)]
pub struct ApiState {
    pub store: Store,
    pub bus: Bus,
    pub host: Arc<dyn OperatorInbox>,
    pub a2a: Option<Arc<t3rnel_power_testing_a2a::A2aState>>,
    pub launcher: Option<Arc<dyn RunLauncher>>,
    pub config: Arc<RwLock<EngineConfig>>,
    pub console_dir: Option<PathBuf>,
    pub operator_token: Arc<String>,
    pub viewer_token: Option<Arc<String>>,
    pub sse_semaphore: Arc<Semaphore>,
    pub metrics: Arc<ApiMetrics>,
}

impl ApiState {
    pub fn new(
        store: Store,
        bus: Bus,
        host: Arc<dyn OperatorInbox>,
        a2a: Option<Arc<t3rnel_power_testing_a2a::A2aState>>,
    ) -> Self {
        let cfg = EngineConfig::default();
        let console_dir = cfg.console_dir.clone();
        let operator_token = Arc::new(
            cfg.api_token
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(generate_ephemeral_token),
        );
        Self {
            store,
            bus,
            host,
            a2a,
            launcher: None,
            config: Arc::new(RwLock::new(cfg)),
            console_dir,
            operator_token,
            viewer_token: None,
            sse_semaphore: Arc::new(Semaphore::new(MAX_SSE_CONNECTIONS)),
            metrics: Arc::new(ApiMetrics::default()),
        }
    }

    pub fn with_launcher(mut self, launcher: Arc<dyn RunLauncher>) -> Self {
        self.launcher = Some(launcher);
        self
    }

    pub fn with_config(mut self, cfg: EngineConfig) -> Self {
        self.console_dir = cfg.console_dir.clone();
        if let Some(tok) = cfg.api_token.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            self.operator_token = Arc::new(tok.to_string());
        }
        self.config = Arc::new(RwLock::new(cfg));
        self
    }

    pub fn with_viewer_token(mut self, token: Option<String>) -> Self {
        self.viewer_token = token
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .map(Arc::new);
        self
    }
}

fn generate_ephemeral_token() -> String {
    let mut buf = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut buf);
    hex::encode(buf)
}

#[derive(Debug)]
pub struct ApiError(pub anyhow::Error, pub StatusCode);

impl ApiError {
    pub fn bad(msg: impl Into<String>) -> Self {
        Self(anyhow::anyhow!("{}", msg.into()), StatusCode::BAD_REQUEST)
    }

    pub fn unauthorized(msg: impl Into<String>) -> Self {
        Self(anyhow::anyhow!("{}", msg.into()), StatusCode::UNAUTHORIZED)
    }

    pub fn forbidden(msg: impl Into<String>) -> Self {
        Self(anyhow::anyhow!("{}", msg.into()), StatusCode::FORBIDDEN)
    }

    pub fn not_found(what: &str) -> Self {
        Self(anyhow::anyhow!("{} not found", what), StatusCode::NOT_FOUND)
    }

    pub fn conflict(msg: impl Into<String>) -> Self {
        Self(anyhow::anyhow!("{}", msg.into()), StatusCode::CONFLICT)
    }

    pub fn unprocessable(msg: impl Into<String>) -> Self {
        Self(
            anyhow::anyhow!("{}", msg.into()),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
    }

    pub fn too_many_requests(msg: impl Into<String>) -> Self {
        Self(
            anyhow::anyhow!("{}", msg.into()),
            StatusCode::TOO_MANY_REQUESTS,
        )
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        Self(e, StatusCode::INTERNAL_SERVER_ERROR)
    }
}

impl From<serde_json::Error> for ApiError {
    fn from(e: serde_json::Error) -> Self {
        Self(anyhow::anyhow!(e), StatusCode::BAD_REQUEST)
    }
}

impl From<StoreError> for ApiError {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::InvalidInput(msg) | StoreError::InvalidBackend(msg) => Self::bad(msg),
            other => Self(anyhow::anyhow!(other), StatusCode::INTERNAL_SERVER_ERROR),
        }
    }
}

impl From<CryptoError> for ApiError {
    fn from(e: CryptoError) -> Self {
        Self::unprocessable(e.to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let code = self.1;
        let body = json!({
            "error": self.0.to_string(),
            "status": code.as_u16(),
        });
        (code, Json(body)).into_response()
    }
}
