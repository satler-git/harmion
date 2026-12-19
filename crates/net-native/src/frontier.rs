//! App API frontier observation and bounded long-poll waits.
use crate::{Error, SharedStore, SystemHost};
use harmion_node::{
    access::Credential,
    application::Host,
    frontier::{self, Frontier, MAX_TIMEOUT_MS, MAX_WAITERS, MAX_WAITERS_PER_APP, Status},
};
use harmion_protocol::AppId;
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::OwnedSemaphorePermit;
use tokio::time::Instant;

#[derive(Default)]
struct Active {
    total: usize,
    per_app: BTreeMap<AppId, usize>,
}

pub(crate) struct Service {
    active: Mutex<Active>,
}

impl Service {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            active: Mutex::new(Active::default()),
        })
    }

    fn acquire(self: &Arc<Self>, app: AppId) -> Result<Waiter, Error> {
        let mut active = self
            .active
            .lock()
            .map_err(|_| harmion_node::Error::Storage("frontier waiters poisoned".into()))?;
        let for_app = active.per_app.get(&app).copied().unwrap_or(0);
        if active.total >= MAX_WAITERS || for_app >= MAX_WAITERS_PER_APP {
            return Err(harmion_node::Error::FrontierCapacity.into());
        }
        active.total += 1;
        *active.per_app.entry(app).or_insert(0) += 1;
        Ok(Waiter {
            service: self.clone(),
            app,
        })
    }
}

struct Waiter {
    service: Arc<Service>,
    app: AppId,
}

impl Drop for Waiter {
    fn drop(&mut self) {
        if let Ok(mut active) = self.service.active.lock() {
            active.total = active.total.saturating_sub(1);
            if let Some(count) = active.per_app.get_mut(&self.app) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    active.per_app.remove(&self.app);
                }
            }
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct WaitRequest {
    frontier: String,
    #[serde(default = "default_timeout")]
    timeout_ms: u64,
}

fn default_timeout() -> u64 {
    frontier::DEFAULT_TIMEOUT_MS
}

fn invalid() -> Error {
    harmion_node::Error::InvalidRequest.into()
}

pub(crate) async fn current<S: harmion_node::storage::Store + Send + 'static>(
    store: &SharedStore<S>,
    credential: Credential,
    body: &[u8],
) -> Result<Json, Error> {
    if !body.is_empty() {
        return Err(invalid());
    }
    let frontier = store
        .run(move |db| frontier::current(db, &credential, SystemHost.now_micros()))
        .await?;
    Ok(json!({ "frontier": frontier.encode_hex() }))
}

/// `permit` bounds request admission until the wait has been validated and
/// registered. It is released before sleeping so long polls do not starve
/// ordinary App API requests of the node's request slots.
pub(crate) async fn wait<S: harmion_node::storage::Store + Send + 'static>(
    store: &SharedStore<S>,
    service: Arc<Service>,
    credential: Credential,
    body: &[u8],
    permit: OwnedSemaphorePermit,
) -> Result<Json, Error> {
    let request: WaitRequest = serde_json::from_slice(body).map_err(|_| invalid())?;
    if request.timeout_ms > MAX_TIMEOUT_MS {
        return Err(invalid());
    }
    let target = Frontier::parse_hex(&request.frontier)?;
    let deadline = Instant::now() + Duration::from_millis(request.timeout_ms);
    // Subscribe before sampling so a commit between check and sleep is observed.
    let mut changes = store.changes.subscribe();
    let first = {
        let credential = credential.clone();
        store
            .run(move |db| frontier::evaluate(db, &credential, SystemHost.now_micros(), &target))
            .await?
    };
    if first.status == Status::Accepted {
        return Ok(accepted());
    }
    if request.timeout_ms == 0 {
        return Ok(timed_out());
    }
    let _slot = match service.acquire(first.app) {
        Ok(slot) => slot,
        Err(capacity) => {
            let credential = credential.clone();
            let check = store
                .run(move |db| {
                    frontier::evaluate(db, &credential, SystemHost.now_micros(), &target)
                })
                .await?;
            if check.status == Status::Accepted {
                return Ok(accepted());
            }
            return Err(capacity);
        }
    };
    drop(permit);
    let mut expires_at = first.expires_at;
    loop {
        if Instant::now() >= deadline {
            return finish(&store, &credential, &target).await;
        }
        let wake = next_wake(expires_at, deadline);
        tokio::select! {
            changed = changes.changed() => {
                if changed.is_err() {
                    return Err(harmion_node::Error::Storage(
                        "frontier change channel closed".into(),
                    )
                    .into());
                }
            }
            _ = tokio::time::sleep_until(wake) => {}
        }
        let credential = credential.clone();
        let check = store
            .run(move |db| frontier::evaluate(db, &credential, SystemHost.now_micros(), &target))
            .await?;
        if check.status == Status::Accepted {
            return Ok(accepted());
        }
        expires_at = check.expires_at;
        if Instant::now() >= deadline {
            return Ok(timed_out());
        }
    }
}

async fn finish<S: harmion_node::storage::Store + Send + 'static>(
    store: &SharedStore<S>,
    credential: &Credential,
    target: &Frontier,
) -> Result<Json, Error> {
    let credential = credential.clone();
    let target = *target;
    let check = store
        .run(move |db| frontier::evaluate(db, &credential, SystemHost.now_micros(), &target))
        .await?;
    Ok(match check.status {
        Status::Accepted => accepted(),
        Status::Pending => timed_out(),
    })
}

fn next_wake(expires_at: i64, deadline: Instant) -> Instant {
    let remaining = expires_at.saturating_sub(SystemHost.now_micros());
    if remaining <= 0 {
        return Instant::now();
    }
    let expiry = Instant::now()
        .checked_add(Duration::from_micros(remaining as u64))
        .unwrap_or(deadline);
    deadline.min(expiry)
}

fn accepted() -> Json {
    json!({"accepted": true, "timed_out": false})
}

fn timed_out() -> Json {
    json!({"accepted": false, "timed_out": true})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_wait_limits_are_global_and_per_app() {
        let service = Service::new();
        let mut slots = Vec::new();
        for app_index in 1..=(MAX_WAITERS / MAX_WAITERS_PER_APP) as u8 {
            let app = AppId([app_index; 32]);
            for _ in 0..MAX_WAITERS_PER_APP {
                slots.push(service.acquire(app).unwrap());
            }
            assert!(matches!(
                service.acquire(app),
                Err(Error::Node(harmion_node::Error::FrontierCapacity))
            ));
        }
        assert_eq!(slots.len(), MAX_WAITERS);
        assert!(matches!(
            service.acquire(AppId([99; 32])),
            Err(Error::Node(harmion_node::Error::FrontierCapacity))
        ));
        slots.pop();
        let third = AppId([99; 32]);
        let slot = service.acquire(third).unwrap();
        drop(slot);
        drop(slots);
        let first = AppId([1; 32]);
        let mut small = Vec::new();
        for _ in 0..MAX_WAITERS_PER_APP {
            small.push(service.acquire(first).unwrap());
        }
        assert!(matches!(
            service.acquire(first),
            Err(Error::Node(harmion_node::Error::FrontierCapacity))
        ));
        drop(small);
        assert!(service.acquire(first).is_ok());
    }

    #[test]
    fn wait_request_rejects_unknown_fields_and_bad_ranges() {
        let token = Frontier::new(
            harmion_domain::NodeId([1; 32]),
            harmion_protocol::LogEpoch([2; 32]),
            1,
        );
        let valid = format!(r#"{{"frontier":"{}","timeout_ms":0}}"#, token.encode_hex());
        assert!(serde_json::from_str::<WaitRequest>(&valid).is_ok());
        let unknown = format!(
            r#"{{"frontier":"{}","timeout_ms":0,"extra":1}}"#,
            token.encode_hex()
        );
        assert!(serde_json::from_str::<WaitRequest>(&unknown).is_err());
        let negative = format!(r#"{{"frontier":"{}","timeout_ms":-1}}"#, token.encode_hex());
        assert!(serde_json::from_str::<WaitRequest>(&negative).is_err());
        let too_large = format!(
            r#"{{"frontier":"{}","timeout_ms":30001}}"#,
            token.encode_hex()
        );
        let parsed = serde_json::from_str::<WaitRequest>(&too_large).unwrap();
        assert!(parsed.timeout_ms > MAX_TIMEOUT_MS);
    }
}
