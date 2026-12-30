//! Background Interpreter v2 workers.
//!
//! `interpreter-call` can run for seconds and `interpreter-watch` blocks for up
//! to 20 seconds. Both run on dedicated worker threads with their own
//! connections so the UI thread never blocks and `interpreter-cancel` can be
//! sent from another connection while a call is still waiting.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::Duration;

use crate::source::{
    InterpreterCallError, InterpreterCallRequest, InterpreterCallResult, InterpreterList,
    InterpreterTransport, InterpreterWatchRequest,
};

/// One call request plus the UI cache coordinates for its result.
#[derive(Clone, Debug)]
pub(crate) struct InterpreterWorkerRequest {
    pub(crate) owner_id: String,
    pub(crate) key: String,
    pub(crate) fingerprint: u64,
    pub(crate) request: InterpreterCallRequest,
}

/// Results delivered to the UI thread. The worker never touches UI state.
#[derive(Clone, Debug)]
pub(crate) enum InterpreterEvent {
    Finished {
        owner_id: String,
        key: String,
        fingerprint: u64,
        invocation_id: String,
        result: Result<InterpreterCallResult, InterpreterCallError>,
    },
}

/// The UI-facing side of an Interpreter call executor.
pub(crate) trait InterpreterRunner {
    /// Whether calls run off the UI thread. The immediate test runner answers
    /// false so synchronous tests keep resolving inside the prefetch pass.
    fn is_async(&self) -> bool {
        false
    }
    fn submit(&self, _request: InterpreterWorkerRequest) {}
    /// Sends `interpreter-cancel` on a separate connection. Never blocks the
    /// UI thread.
    fn cancel(&self, _invocation_id: &str) {}
    fn try_take(&self) -> Option<InterpreterEvent> {
        None
    }
}

/// Runner used when the source has no `Send + Sync` interpreter transport.
/// The caller resolves synchronously through [`crate::source::WikiSource`].
pub(crate) struct ImmediateInterpreterRunner;

impl InterpreterRunner for ImmediateInterpreterRunner {}

/// Production runner: one thread per call so a long call never blocks another
/// and cancelling one invocation never waits on its request.
pub(crate) struct ThreadedInterpreterRunner {
    events: Rc<RefCell<Receiver<InterpreterEvent>>>,
    sender: Sender<InterpreterEvent>,
    transport: Arc<dyn InterpreterTransport>,
}

impl ThreadedInterpreterRunner {
    pub(crate) fn new(transport: Arc<dyn InterpreterTransport>) -> Self {
        let (sender, receiver) = channel();
        Self {
            events: Rc::new(RefCell::new(receiver)),
            sender,
            transport,
        }
    }
}

impl InterpreterRunner for ThreadedInterpreterRunner {
    fn is_async(&self) -> bool {
        true
    }

    fn submit(&self, request: InterpreterWorkerRequest) {
        let transport = self.transport.clone();
        let sender = self.sender.clone();
        thread::spawn(move || {
            let result = transport.call(&request.request);
            let _ = sender.send(InterpreterEvent::Finished {
                owner_id: request.owner_id,
                key: request.key,
                fingerprint: request.fingerprint,
                invocation_id: request.request.invocation_id,
                result,
            });
        });
    }

    fn cancel(&self, invocation_id: &str) {
        let transport = self.transport.clone();
        let invocation_id = invocation_id.to_owned();
        thread::spawn(move || {
            if let Err(error) = transport.cancel(&invocation_id) {
                eprintln!("wiki-gui: interpreter-cancel failed: {}", error.message);
            }
        });
    }

    fn try_take(&self) -> Option<InterpreterEvent> {
        self.events.borrow().try_recv().ok()
    }
}

/// Plain events from the background watch loop.
#[derive(Clone, Debug)]
pub(crate) enum InterpreterWatchEvent {
    /// A fresh `interpreter-list` snapshot.
    Providers(InterpreterList),
    /// The server does not implement the node-backed Interpreter bridge.
    Unsupported,
    /// A transient transport or RPC failure; the worker retries.
    Failed(String),
}

/// The UI-facing side of the provider list watcher.
pub(crate) trait InterpreterWatchRunner {
    fn is_active(&self) -> bool {
        false
    }
    fn try_take(&self) -> Option<InterpreterWatchEvent> {
        None
    }
    #[cfg(test)]
    fn wait_take(&self, _timeout: Duration) -> Option<InterpreterWatchEvent> {
        None
    }
}

pub(crate) struct EmptyInterpreterWatchRunner;

impl InterpreterWatchRunner for EmptyInterpreterWatchRunner {}

/// Dedicated thread for `interpreter-list` + `interpreter-watch`.
///
/// A `reset_required` response (or a `changed` notification) always re-fetches
/// `interpreter-list` before watching again. The 20-second long poll never
/// runs on the UI thread.
pub(crate) struct ThreadedInterpreterWatch {
    events: Rc<RefCell<Receiver<InterpreterWatchEvent>>>,
    stop: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
}

impl ThreadedInterpreterWatch {
    pub(crate) fn new(transport: Arc<dyn InterpreterTransport>) -> Self {
        let (sender, receiver) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let active = Arc::new(AtomicBool::new(true));
        let worker_stop = Arc::clone(&stop);
        let worker_active = Arc::clone(&active);
        thread::spawn(move || {
            run_watch(transport, sender, worker_stop, worker_active);
        });
        Self {
            events: Rc::new(RefCell::new(receiver)),
            stop,
            active,
        }
    }
}

impl Drop for ThreadedInterpreterWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl InterpreterWatchRunner for ThreadedInterpreterWatch {
    fn is_active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }

    fn try_take(&self) -> Option<InterpreterWatchEvent> {
        self.events.borrow().try_recv().ok()
    }

    #[cfg(test)]
    fn wait_take(&self, timeout: Duration) -> Option<InterpreterWatchEvent> {
        self.events.borrow().recv_timeout(timeout).ok()
    }
}

fn run_watch(
    transport: Arc<dyn InterpreterTransport>,
    sender: Sender<InterpreterWatchEvent>,
    stop: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
) {
    let mut backoff = Duration::from_millis(500);
    'outer: while !stop.load(Ordering::SeqCst) {
        let list = match transport.list() {
            Ok(list) => list,
            Err(error) if error.is_unsupported() => {
                let _ = sender.send(InterpreterWatchEvent::Unsupported);
                break;
            }
            Err(error) => {
                if sender
                    .send(InterpreterWatchEvent::Failed(error.message))
                    .is_err()
                {
                    break;
                }
                sleep_cancellable(backoff, &stop);
                backoff = (backoff * 2).min(Duration::from_secs(10));
                continue;
            }
        };
        backoff = Duration::from_millis(500);
        let mut epoch = list.watch_epoch.clone();
        let mut sequence = list.sequence.clone();
        if sender.send(InterpreterWatchEvent::Providers(list)).is_err() {
            break;
        }
        while !stop.load(Ordering::SeqCst) {
            let request = InterpreterWatchRequest {
                watch_epoch: epoch.clone(),
                since_sequence: sequence.clone(),
                wait_ms: Some(20_000),
            };
            match transport.watch(&request) {
                Ok(response) => {
                    if response.reset_required {
                        // Node restart or epoch change: always take a fresh
                        // list snapshot before watching again.
                        continue 'outer;
                    }
                    if !response.watch_epoch.is_empty() {
                        epoch = response.watch_epoch;
                    }
                    if !response.sequence.is_empty() {
                        sequence = response.sequence;
                    }
                    if response.changed {
                        // The visible set changed; refresh providers and digests.
                        continue 'outer;
                    }
                }
                Err(error) if error.is_unsupported() => {
                    let _ = sender.send(InterpreterWatchEvent::Unsupported);
                    active.store(false, Ordering::SeqCst);
                    return;
                }
                Err(error) => {
                    if sender
                        .send(InterpreterWatchEvent::Failed(error.message))
                        .is_err()
                    {
                        active.store(false, Ordering::SeqCst);
                        return;
                    }
                    sleep_cancellable(backoff, &stop);
                    backoff = (backoff * 2).min(Duration::from_secs(10));
                    continue 'outer;
                }
            }
        }
    }
    active.store(false, Ordering::SeqCst);
}

fn sleep_cancellable(duration: Duration, stop: &AtomicBool) {
    let deadline = std::time::Instant::now() + duration;
    while !stop.load(Ordering::SeqCst) {
        let now = std::time::Instant::now();
        if now >= deadline {
            break;
        }
        thread::sleep((deadline - now).min(Duration::from_millis(50)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::{
        InterpreterCallRequest, InterpreterCallResult, InterpreterList, InterpreterProvider,
        InterpreterRpcError, InterpreterWatch,
    };
    use std::sync::Mutex;

    fn unsupported() -> InterpreterRpcError {
        InterpreterRpcError {
            code: Some(501),
            contract_code: "unsupported".to_owned(),
            message: "unsupported".to_owned(),
            affects_status: false,
        }
    }

    struct ScriptedTransport {
        lists: Mutex<Vec<Result<InterpreterList, InterpreterRpcError>>>,
        watches: Mutex<Vec<Result<InterpreterWatch, InterpreterRpcError>>>,
        list_calls: Mutex<Vec<()>>,
        watch_calls: Mutex<Vec<InterpreterWatchRequest>>,
    }

    impl ScriptedTransport {
        fn new(
            lists: Vec<Result<InterpreterList, InterpreterRpcError>>,
            watches: Vec<Result<InterpreterWatch, InterpreterRpcError>>,
        ) -> Arc<Self> {
            Arc::new(Self {
                lists: Mutex::new(lists),
                watches: Mutex::new(watches),
                list_calls: Mutex::new(Vec::new()),
                watch_calls: Mutex::new(Vec::new()),
            })
        }
    }

    impl InterpreterTransport for ScriptedTransport {
        fn list(&self) -> Result<InterpreterList, InterpreterRpcError> {
            self.list_calls.lock().unwrap().push(());
            let mut lists = self.lists.lock().unwrap();
            if lists.is_empty() {
                return Err(unsupported());
            }
            lists.remove(0)
        }

        fn describe(&self, _name: &str) -> Result<InterpreterProvider, InterpreterRpcError> {
            Err(unsupported())
        }

        fn call(
            &self,
            _request: &InterpreterCallRequest,
        ) -> Result<InterpreterCallResult, InterpreterCallError> {
            Err(InterpreterCallError::Cancelled)
        }

        fn cancel(&self, _invocation_id: &str) -> Result<(), InterpreterRpcError> {
            Ok(())
        }

        fn watch(
            &self,
            request: &InterpreterWatchRequest,
        ) -> Result<InterpreterWatch, InterpreterRpcError> {
            self.watch_calls.lock().unwrap().push(request.clone());
            let mut watches = self.watches.lock().unwrap();
            if watches.is_empty() {
                return Err(unsupported());
            }
            watches.remove(0)
        }
    }

    fn provider(name: &str, digest: &str) -> InterpreterProvider {
        InterpreterProvider {
            provider_id: "ab".repeat(32),
            name: name.to_owned(),
            manifest_digest: digest.to_owned(),
            ..InterpreterProvider::default()
        }
    }

    #[test]
    fn reset_required_refetches_the_list_on_the_watch_thread() {
        let old = InterpreterList {
            watch_epoch: "aa".repeat(32),
            sequence: "4".to_owned(),
            providers: vec![provider("wiki/backlinks", &"11".repeat(32))],
        };
        let new = InterpreterList {
            watch_epoch: "bb".repeat(32),
            sequence: "0".to_owned(),
            providers: vec![provider("wiki/backlinks", &"22".repeat(32))],
        };
        let transport = ScriptedTransport::new(
            vec![Ok(old), Ok(new)],
            vec![
                Ok(InterpreterWatch {
                    reset_required: true,
                    watch_epoch: "bb".repeat(32),
                    sequence: "0".to_owned(),
                    changed: true,
                }),
                Ok(InterpreterWatch {
                    reset_required: false,
                    watch_epoch: "bb".repeat(32),
                    sequence: "1".to_owned(),
                    changed: false,
                }),
            ],
        );
        let watch = ThreadedInterpreterWatch::new(transport.clone());
        let first = watch.wait_take(Duration::from_secs(2)).expect("first list");
        assert!(matches!(&first, InterpreterWatchEvent::Providers(list) if list.sequence == "4"));
        let second = watch
            .wait_take(Duration::from_secs(2))
            .expect("list refetched after reset_required");
        match second {
            InterpreterWatchEvent::Providers(list) => {
                assert_eq!(list.watch_epoch, "bb".repeat(32));
                assert_eq!(list.sequence, "0");
                assert_eq!(list.providers[0].manifest_digest, "22".repeat(32));
            }
            other => panic!("expected providers, got {other:?}"),
        }
        assert_eq!(transport.list_calls.lock().unwrap().len(), 2);
        let calls = transport.watch_calls.lock().unwrap();
        assert_eq!(calls[0].watch_epoch, "aa".repeat(32));
        assert_eq!(calls[0].since_sequence, "4");
        assert_eq!(calls[1].watch_epoch, "bb".repeat(32));
        assert_eq!(calls[1].since_sequence, "0");
    }

    #[test]
    fn changed_notification_also_refreshes_the_provider_list() {
        let first = InterpreterList {
            watch_epoch: "aa".repeat(32),
            sequence: "1".to_owned(),
            providers: Vec::new(),
        };
        let second = InterpreterList {
            watch_epoch: "aa".repeat(32),
            sequence: "2".to_owned(),
            providers: vec![provider("wiki/outline", &"33".repeat(32))],
        };
        let transport = ScriptedTransport::new(
            vec![Ok(first), Ok(second)],
            vec![Ok(InterpreterWatch {
                reset_required: false,
                watch_epoch: "aa".repeat(32),
                sequence: "2".to_owned(),
                changed: true,
            })],
        );
        let watch = ThreadedInterpreterWatch::new(transport.clone());
        let _ = watch.wait_take(Duration::from_secs(2)).expect("first list");
        let refreshed = watch
            .wait_take(Duration::from_secs(2))
            .expect("refreshed list");
        match refreshed {
            InterpreterWatchEvent::Providers(list) => {
                assert_eq!(list.sequence, "2");
                assert_eq!(list.providers.len(), 1);
            }
            other => panic!("expected providers, got {other:?}"),
        }
        assert_eq!(transport.list_calls.lock().unwrap().len(), 2);
    }

    #[test]
    fn unsupported_watch_reports_and_stops() {
        let transport = ScriptedTransport::new(Vec::new(), Vec::new());
        let watch = ThreadedInterpreterWatch::new(transport);
        assert!(matches!(
            watch.wait_take(Duration::from_secs(2)),
            Some(InterpreterWatchEvent::Unsupported)
        ));
    }
}
