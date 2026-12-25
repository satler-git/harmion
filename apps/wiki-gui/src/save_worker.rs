//! Save I/O workers and the channel-facing handles used by the UI thread.
//!
//! A runner receives plain requests and returns plain results. It never owns a
//! `DocumentBuffer`, a signal or another UI value. The UI thread stays the only
//! place that interprets a receipt, decides a conflict, updates the write log
//! and builds the next plan.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::source::{SourceError, WikiSource};
use crate::write::{WritePlan, WriteReceipt};

/// A blocking save transport that is safe to call from a worker thread.
pub(crate) trait SaveTransport: Send + Sync {
    fn save_plan(&self, plan: &WritePlan) -> Result<WriteReceipt, SourceError>;
    fn fresh_workspace(
        &self,
        id: &str,
    ) -> Result<crate::source::Workspace, crate::source::BasisFailure>;
}

pub(crate) enum SaveRequest {
    Plan {
        plan: WritePlan,
        cancel: Arc<AtomicBool>,
    },
    Basis {
        id: String,
        check_id: u64,
    },
}

#[derive(Clone, Debug)]
pub(crate) enum SaveEvent {
    Plan {
        request_id: String,
        result: Result<WriteReceipt, SourceError>,
    },
    /// An attempt had an unknown outcome and the worker is retrying the same
    /// plan. The UI keeps the plan pending and only updates its error surface.
    PlanRetry {
        request_id: String,
        error: SourceError,
    },
    Basis {
        id: String,
        check_id: u64,
        result: Box<Result<crate::source::Workspace, crate::source::BasisFailure>>,
    },
}

/// The UI-facing side of a save executor.
pub(crate) trait SaveRunner {
    fn submit_plan(&self, plan: WritePlan);
    fn submit_basis(&self, id: String, check_id: u64);
    /// Stops the worker's own retry loop for `request_id`. The UI has already
    /// dropped the pending plan, so a result produced after this is ignored.
    fn cancel_plan(&self, _request_id: &str) {}
    fn try_take(&self) -> Option<SaveEvent>;
    /// Whether saves continue after this call without another UI request. The
    /// immediate test runner answers false so existing synchronous tests keep
    /// driving retries through the UI.
    fn is_async(&self) -> bool;
    #[cfg(test)]
    fn wait_take(&self, timeout: Duration) -> Option<SaveEvent>;
}

/// Production runner: one dispatcher and one thread per request. Different
/// Contents therefore run concurrently, while the UI coordinator still allows
/// only one plan per Content.
pub(crate) struct ThreadedSaveRunner {
    requests: Sender<SaveRequest>,
    results: Rc<RefCell<Receiver<SaveEvent>>>,
    cancels: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
}

impl ThreadedSaveRunner {
    pub(crate) fn new(
        transport: Arc<dyn SaveTransport>,
        retry_initial: Duration,
        retry_max: Duration,
    ) -> Self {
        let (request_tx, request_rx) = channel::<SaveRequest>();
        let (result_tx, result_rx) = channel::<SaveEvent>();
        let cancels: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let worker_cancels = cancels.clone();
        thread::spawn(move || {
            while let Ok(request) = request_rx.recv() {
                let transport = transport.clone();
                let result_tx = result_tx.clone();
                let worker_cancels = worker_cancels.clone();
                thread::spawn(move || match request {
                    SaveRequest::Plan { plan, cancel } => {
                        let request_id = plan.request_id.clone();
                        let mut attempt = 0u32;
                        loop {
                            if cancel.load(Ordering::Relaxed) {
                                break;
                            }
                            match transport.save_plan(&plan) {
                                Err(error) if error.is_unknown() => {
                                    if cancel.load(Ordering::Relaxed) {
                                        break;
                                    }
                                    let retry = SaveEvent::PlanRetry {
                                        request_id: request_id.clone(),
                                        error,
                                    };
                                    if result_tx.send(retry).is_err() {
                                        break;
                                    }
                                    let delay = backoff(retry_initial, retry_max, attempt);
                                    if sleep_cancellable(delay, &cancel) {
                                        break;
                                    }
                                    attempt = attempt.saturating_add(1);
                                }
                                result => {
                                    if !cancel.load(Ordering::Relaxed) {
                                        let _ = result_tx.send(SaveEvent::Plan {
                                            request_id: request_id.clone(),
                                            result,
                                        });
                                    }
                                    break;
                                }
                            }
                        }
                        worker_cancels
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .remove(&request_id);
                    }
                    SaveRequest::Basis { id, check_id } => {
                        let result = transport.fresh_workspace(&id);
                        let _ = result_tx.send(SaveEvent::Basis {
                            id,
                            check_id,
                            result: Box::new(result),
                        });
                    }
                });
            }
        });
        Self {
            requests: request_tx,
            results: Rc::new(RefCell::new(result_rx)),
            cancels,
        }
    }
}

/// Sleeps in short steps so a cancelled retry loop stops promptly even
/// during the longest backoff. Returns whether it was cancelled.
fn sleep_cancellable(delay: Duration, cancel: &AtomicBool) -> bool {
    let deadline = Instant::now() + delay;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return cancel.load(Ordering::Relaxed);
        }
        thread::sleep((deadline - now).min(Duration::from_millis(25)));
    }
}

fn backoff(initial: Duration, maximum: Duration, attempt: u32) -> Duration {
    let factor = 1u32.checked_shl(attempt.min(20)).unwrap_or(u32::MAX);
    initial.checked_mul(factor).unwrap_or(maximum).min(maximum)
}

impl SaveRunner for ThreadedSaveRunner {
    fn submit_plan(&self, plan: WritePlan) {
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancels
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(plan.request_id.clone(), cancel.clone());
        let _ = self.requests.send(SaveRequest::Plan { plan, cancel });
    }

    fn submit_basis(&self, id: String, check_id: u64) {
        let _ = self.requests.send(SaveRequest::Basis { id, check_id });
    }

    fn cancel_plan(&self, request_id: &str) {
        if let Some(cancel) = self
            .cancels
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(request_id)
        {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    fn try_take(&self) -> Option<SaveEvent> {
        self.results.borrow().try_recv().ok()
    }

    fn is_async(&self) -> bool {
        true
    }

    #[cfg(test)]
    fn wait_take(&self, timeout: Duration) -> Option<SaveEvent> {
        self.results.borrow().recv_timeout(timeout).ok()
    }
}

/// Test runner that performs each request immediately on the UI thread and
/// queues the result. It keeps the existing synchronous tests deterministic;
/// production constructs the threaded runner from the source's transport.
pub(crate) struct ImmediateSaveRunner {
    source: Rc<dyn WikiSource>,
    events: RefCell<VecDeque<SaveEvent>>,
}

impl ImmediateSaveRunner {
    pub(crate) fn new(source: Rc<dyn WikiSource>) -> Self {
        Self {
            source,
            events: RefCell::new(VecDeque::new()),
        }
    }
}

impl SaveRunner for ImmediateSaveRunner {
    fn submit_plan(&self, plan: WritePlan) {
        let request_id = plan.request_id.clone();
        let result = self.source.save_plan(&plan);
        self.events
            .borrow_mut()
            .push_back(SaveEvent::Plan { request_id, result });
    }

    fn submit_basis(&self, id: String, check_id: u64) {
        let result = self.source.fresh_workspace(&id);
        self.events.borrow_mut().push_back(SaveEvent::Basis {
            id,
            check_id,
            result: Box::new(result),
        });
    }

    fn try_take(&self) -> Option<SaveEvent> {
        self.events.borrow_mut().pop_front()
    }

    fn is_async(&self) -> bool {
        false
    }

    #[cfg(test)]
    fn wait_take(&self, _timeout: Duration) -> Option<SaveEvent> {
        self.try_take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::write::{OperationReceipt, WriteBasis, WriteOperation, WriteStatus};
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::sync::Mutex;
    use std::sync::mpsc::{Sender, SyncSender, sync_channel};

    type ControlledReply = SyncSender<Result<WriteReceipt, SourceError>>;
    type ControlledRequest = (WritePlan, ControlledReply);
    type ControlledReceiver = std::sync::mpsc::Receiver<ControlledRequest>;

    struct ControlledTransport {
        requests: Mutex<Sender<ControlledRequest>>,
    }

    impl SaveTransport for ControlledTransport {
        fn save_plan(&self, plan: &WritePlan) -> Result<WriteReceipt, SourceError> {
            let (sender, receiver) = sync_channel(1);
            self.requests
                .lock()
                .expect("requests")
                .send((plan.clone(), sender))
                .expect("request receiver");
            receiver.recv().expect("response")
        }

        fn fresh_workspace(
            &self,
            _id: &str,
        ) -> Result<crate::source::Workspace, crate::source::BasisFailure> {
            Err(crate::source::BasisFailure::unhealthy("not used"))
        }
    }

    fn plan(id: &str, body: &str, request: u64) -> WritePlan {
        WritePlan {
            request_id: format!("{request:064x}"),
            operations: vec![WriteOperation {
                id: id.to_owned(),
                basis: WriteBasis::default(),
                body: body.to_owned(),
                revision: 1,
            }],
        }
    }

    fn receipt(plan: &WritePlan) -> WriteReceipt {
        WriteReceipt {
            request_id: plan.request_id.clone(),
            sequence: 1,
            operations: plan
                .operations
                .iter()
                .map(|operation| OperationReceipt {
                    id: operation.id.clone(),
                    status: WriteStatus::Saved,
                    rev: 2,
                    update_id: format!("u:{}", operation.id),
                    body_update_id: Some(format!("u:{}", operation.id)),
                    edit_token: format!("t:{}", operation.id),
                    updated_at: 1,
                    conflicts: Vec::new(),
                    conflicts_omitted: false,
                    deletion_conflict: false,
                    stored_body: Some(operation.body.clone()),
                })
                .collect(),
        }
    }

    fn controlled() -> (Arc<ControlledTransport>, ControlledReceiver) {
        let (sender, receiver) = channel();
        (
            Arc::new(ControlledTransport {
                requests: Mutex::new(sender),
            }),
            receiver,
        )
    }

    #[test]
    fn different_contents_run_concurrently_without_head_of_line_blocking() {
        let (transport, requests) = controlled();
        let runner = ThreadedSaveRunner::new(transport, Duration::ZERO, Duration::ZERO);
        let first = plan("p1", "one", 1);
        let second = plan("p2", "two", 2);
        runner.submit_plan(first.clone());
        runner.submit_plan(second.clone());

        // Both requests must reach the transport before either response is
        // produced. A single shared worker would deadlock here.
        let (seen_first, reply_first) = requests.recv_timeout(Duration::from_secs(2)).unwrap();
        let (seen_second, reply_second) = requests.recv_timeout(Duration::from_secs(2)).unwrap();
        let ids: std::collections::BTreeSet<String> = [
            seen_first.operations[0].id.clone(),
            seen_second.operations[0].id.clone(),
        ]
        .into_iter()
        .collect();
        assert_eq!(
            ids,
            ["p1".to_owned(), "p2".to_owned()].into_iter().collect()
        );

        let mut received = vec![(seen_first, reply_first), (seen_second, reply_second)];
        let p2_index = received
            .iter()
            .position(|(plan, _)| plan.operations[0].id == "p2")
            .expect("p2 request");
        let (p2, reply_p2) = received.remove(p2_index);
        let (p1, reply_p1) = received.remove(0);
        reply_p2.send(Ok(receipt(&p2))).unwrap();
        let event = runner
            .wait_take(Duration::from_secs(2))
            .expect("second Content result");
        match event {
            SaveEvent::Plan {
                request_id,
                result: Ok(_),
            } => assert_eq!(request_id, p2.request_id),
            other => panic!("unexpected event {other:?}"),
        }
        reply_p1.send(Ok(receipt(&p1))).unwrap();
        let event = runner
            .wait_take(Duration::from_secs(2))
            .expect("first Content result");
        match event {
            SaveEvent::Plan {
                request_id,
                result: Ok(_),
            } => assert_eq!(request_id, p1.request_id),
            other => panic!("unexpected event {other:?}"),
        }
    }

    #[test]
    fn an_unknown_result_retries_the_same_plan_in_the_worker() {
        let (transport, requests) = controlled();
        let runner = ThreadedSaveRunner::new(transport, Duration::ZERO, Duration::ZERO);
        let original = plan("p1", "body", 3);
        runner.submit_plan(original.clone());

        let (first, reply_first) = requests.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(first.request_id, original.request_id);
        reply_first
            .send(Err(SourceError::plain("response lost")))
            .unwrap();
        let (retry, reply_retry) = requests.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(retry.request_id, original.request_id);
        assert_eq!(retry.operations[0].body, original.operations[0].body);
        reply_retry.send(Ok(receipt(&retry))).unwrap();

        let mut saw_retry = false;
        let mut saw_done = false;
        for _ in 0..2 {
            match runner.wait_take(Duration::from_secs(2)).expect("event") {
                SaveEvent::PlanRetry { request_id, .. } => {
                    assert_eq!(request_id, original.request_id);
                    saw_retry = true;
                }
                SaveEvent::Plan {
                    request_id,
                    result: Ok(_),
                } => {
                    assert_eq!(request_id, original.request_id);
                    saw_done = true;
                }
                other => panic!("unexpected event {other:?}"),
            }
        }
        assert!(saw_retry && saw_done);
    }

    #[test]
    fn cancelling_a_plan_stops_the_worker_retry_loop() {
        let (transport, requests) = controlled();
        let runner = ThreadedSaveRunner::new(
            transport,
            Duration::from_millis(30),
            Duration::from_millis(30),
        );
        let original = plan("p1", "body", 5);
        runner.submit_plan(original.clone());

        let (first, reply_first) = requests.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(first.request_id, original.request_id);
        reply_first
            .send(Err(SourceError::plain("response lost")))
            .unwrap();
        match runner
            .wait_take(Duration::from_secs(2))
            .expect("retry event")
        {
            SaveEvent::PlanRetry { request_id, .. } => {
                assert_eq!(request_id, original.request_id);
            }
            other => panic!("unexpected event {other:?}"),
        }
        runner.cancel_plan(&original.request_id);
        assert!(
            requests.recv_timeout(Duration::from_millis(250)).is_err(),
            "the worker must not send another retry after cancellation"
        );
    }

    #[test]
    fn a_real_socket_disconnect_retries_and_recovers_the_receipt() {
        let path = std::env::temp_dir().join(format!(
            "wiki-gui-worker-disconnect-{}.sock",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).expect("bind socket");
        let socket = path.to_string_lossy().into_owned();
        let original = plan("p1", "body", 4);
        let request_id = original.request_id.clone();
        let server = thread::spawn(move || {
            let (first, _) = listener.accept().expect("first connection");
            {
                let mut line = String::new();
                BufReader::new(first.try_clone().expect("first clone"))
                    .read_line(&mut line)
                    .expect("first request");
            }
            drop(first); // The response is lost before it can be written.

            let (mut second, _) = listener.accept().expect("second connection");
            let mut line = String::new();
            BufReader::new(second.try_clone().expect("second clone"))
                .read_line(&mut line)
                .expect("second request");
            let response = serde_json::json!({
                "id": 1,
                "result": {
                    "request_id": request_id,
                    "sequence": 1,
                    "operations": [{
                        "id": "p1",
                        "status": "saved",
                        "rev": 2,
                        "update_id": "33".repeat(32),
                        "body_update_id": "33".repeat(32),
                        "edit_token": "44".repeat(32),
                        "updated_at": 7,
                        "conflicts": [],
                        "conflicts_omitted": false,
                        "deletion_conflict": false
                    }]
                }
            });
            let mut bytes = serde_json::to_vec(&response).expect("response json");
            bytes.push(b'\n');
            second.write_all(&bytes).expect("response write");
        });

        let transport = Arc::new(crate::source::RpcSaveTransport::new(socket));
        let runner = ThreadedSaveRunner::new(transport, Duration::ZERO, Duration::ZERO);
        runner.submit_plan(original);
        let event = loop {
            match runner
                .wait_take(Duration::from_secs(5))
                .expect("recovered receipt")
            {
                SaveEvent::PlanRetry { .. } => continue,
                event @ SaveEvent::Plan { .. } => break event,
                other => panic!("unexpected event {other:?}"),
            }
        };
        match event {
            SaveEvent::Plan {
                result: Ok(receipt),
                ..
            } => {
                assert_eq!(receipt.operations[0].edit_token, "44".repeat(32));
                assert_eq!(receipt.operations[0].stored_body.as_deref(), Some("body\n"));
            }
            other => panic!("unexpected event {other:?}"),
        }
        server.join().expect("socket server");
        let _ = std::fs::remove_file(path);
    }
}
