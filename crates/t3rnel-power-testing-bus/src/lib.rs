//! Append-only blackboard event bus with bounded FIFO deduplication, compact LISTEN/NOTIFY fan-out, and durable replay.

use anyhow::Result;
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use sqlx::postgres::PgListener;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_store::Store;
use tokio::sync::{broadcast, Mutex, RwLock};
use tracing::{debug, warn};

const PG_CHANNEL: &str = "t3pt_events";
const DEDUP_CAPACITY: usize = 16_384;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PgNotifyRef {
    run_id: RunId,
    seq: i64,
}

/// Bounded FIFO deduplication cache that evicts only the oldest entries once full.
#[derive(Debug)]
pub struct EventDedupCache {
    capacity: usize,
    order: VecDeque<(RunId, i64)>,
    set: HashSet<(RunId, i64)>,
}

impl EventDedupCache {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            capacity: cap,
            order: VecDeque::with_capacity(cap),
            set: HashSet::with_capacity(cap),
        }
    }

    /// Returns `true` if `(run_id, seq)` was newly inserted, `false` if already seen.
    pub fn insert_if_new(&mut self, key: (RunId, i64)) -> bool {
        if self.set.contains(&key) {
            return false;
        }
        if self.set.len() >= self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.set.remove(&oldest);
            }
        }
        self.set.insert(key);
        self.order.push_back(key);
        true
    }

    pub fn len(&self) -> usize {
        self.set.len()
    }

    pub fn is_empty(&self) -> bool {
        self.set.is_empty()
    }
}

#[derive(Clone)]
pub struct Bus {
    store: Store,
    tx: broadcast::Sender<EventEnvelope>,
    seqs: Arc<RwLock<HashMap<RunId, i64>>>,
    seen: Arc<Mutex<EventDedupCache>>,
}

impl Bus {
    pub fn new(store: Store) -> Self {
        let (tx, _) = broadcast::channel(4096);
        let seen = Arc::new(Mutex::new(EventDedupCache::new(DEDUP_CAPACITY)));
        let seqs: Arc<RwLock<HashMap<RunId, i64>>> = Arc::new(RwLock::new(HashMap::new()));

        let bus = Self {
            store: store.clone(),
            tx,
            seqs,
            seen,
        };

        if let Some(pool) = store.pg() {
            if !store.pooled {
                let pool = pool.clone();
                let listener_bus = bus.clone();
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    handle.spawn(async move {
                        listener_bus.run_pg_listener(pool).await;
                    });
                }
            }
        }
        bus
    }

    async fn run_pg_listener(&self, pool: sqlx::PgPool) {
        loop {
            let mut listener = match PgListener::connect_with(&pool).await {
                Ok(l) => l,
                Err(e) => {
                    warn!("pg_listener connect failed ({e}); retrying in 5s");
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                    continue;
                }
            };
            if let Err(e) = listener.listen(PG_CHANNEL).await {
                warn!("pg_listener listen failed ({e}); retrying in 5s");
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                continue;
            }
            debug!("pg_listener active on channel {}", PG_CHANNEL);
            let mut stream = listener.into_stream();
            while let Some(item) = stream.next().await {
                match item {
                    Ok(notif) => {
                        let payload = notif.payload();
                        if let Ok(nr) = serde_json::from_str::<PgNotifyRef>(payload) {
                            match t3rnel_power_testing_store::events::get_by_seq(
                                &self.store,
                                nr.run_id,
                                nr.seq,
                            )
                            .await
                            {
                                Ok(Some(ev)) => self.fan_out_once(ev).await,
                                Ok(None) => {}
                                Err(e) => warn!("pg_listener fetch seq {} failed: {e}", nr.seq),
                            }
                        } else if let Ok(ev) = serde_json::from_str::<EventEnvelope>(payload) {
                            self.fan_out_once(ev).await;
                        }
                    }
                    Err(e) => {
                        warn!("pg_listener stream error: {e}");
                        break;
                    }
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
    }

    async fn fan_out_once(&self, ev: EventEnvelope) {
        let key = (ev.run_id, ev.seq);
        {
            let mut seen = self.seen.lock().await;
            if !seen.insert_if_new(key) {
                return;
            }
        }
        self.seqs.write().await.insert(ev.run_id, ev.seq);
        let _ = self.tx.send(ev);
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub async fn publish(&self, ev: &mut EventEnvelope) -> Result<EventEnvelope> {
        let stored = t3rnel_power_testing_store::events::append(&self.store, ev).await?;
        self.fan_out_once(stored.clone()).await;
        if let Some(pool) = self.store.pg() {
            let nr = PgNotifyRef {
                run_id: stored.run_id,
                seq: stored.seq,
            };
            if let Ok(payload) = serde_json::to_string(&nr) {
                if let Err(e) = sqlx::query("SELECT pg_notify($1, $2)")
                    .bind(PG_CHANNEL)
                    .bind(payload)
                    .execute(pool)
                    .await
                {
                    warn!("pg_notify failed for run {} seq {}: {e}", stored.run_id, stored.seq);
                }
            }
        }
        Ok(stored)
    }

    pub async fn emit(
        &self,
        run_id: RunId,
        cycle: u32,
        kind: EventKind,
        agent: AgentRole,
        payload: serde_json::Value,
    ) -> Result<EventEnvelope> {
        let mut ev = EventEnvelope::new(run_id, cycle, kind, agent).with_payload(payload);
        self.publish(&mut ev).await
    }

    pub fn subscribe(&self) -> broadcast::Receiver<EventEnvelope> {
        self.tx.subscribe()
    }

    pub async fn replay(
        &self,
        run_id: RunId,
        after_seq: i64,
        limit: i64,
        kinds: Option<&[EventKind]>,
        context_id: Option<ContextId>,
    ) -> Result<Vec<EventEnvelope>> {
        t3rnel_power_testing_store::events::after(
            &self.store,
            run_id,
            after_seq,
            limit,
            kinds,
            context_id,
        )
        .await
    }

    pub async fn latest_seq(&self, run_id: RunId) -> Result<i64> {
        if let Some(&s) = self.seqs.read().await.get(&run_id) {
            return Ok(s);
        }
        t3rnel_power_testing_store::events::latest_seq(&self.store, run_id).await
    }
}
