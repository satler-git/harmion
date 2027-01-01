//! Background Interpreter v2 workers.
//!
//! `interpreter-call` can run for seconds and `interpreter-watch` blocks for up
//! to 20 seconds. Both run on dedicated worker threads with their own
//! connections so the UI thread never blocks and `interpreter-cancel` can be
//! sent from another connection while a call is still waiting.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::source::{
    InterpreterCallError, InterpreterCallRequest, InterpreterCallResult, InterpreterList,
    InterpreterTransport, InterpreterWatchRequest,
};

/// Upper bound on simultaneously running Interpreter calls in this app. The
/// node's per-app concurrency limit is 8; leaving headroom keeps the GUI from
/// competing with its own calls for every slot.
const MAX_CONCURRENT_INTERPRETER_CALLS: usize = 6;
/// How many times a 429 `interpreter_capacity` response is retried before the
/// call fails with the capacity error.
const MAX_CAPACITY_RETRIES: u32 = 3;
/// First retry delay for capacity backoff; doubles on each retry.
const CAPACITY_RETRY_BASE_DELAY: Duration = Duration::from_millis(100);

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
    /// A standalone `expanded copy` call finished. It is not tied to an embed
    /// cache entry; the UI applies the result to the clipboard.
    ExpandedCopyFinished {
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
    /// Runs an expanded-copy RPC off the UI thread when supported. Returns
    /// false when the runner is the synchronous test executor.
    fn submit_copy(&self, _request: InterpreterCallRequest) -> bool {
        false
    }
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

enum InterpreterJob {
    Embed(InterpreterWorkerRequest),
    Copy(InterpreterCallRequest),
}

#[derive(Default)]
struct RunnerState {
    /// Every submitted invocation that has not delivered its result yet.
    pending: HashSet<String>,
    /// Invocations cancelled before or during the call.
    cancelled: HashSet<String>,
    /// Invocations currently executing on a worker thread.
    active: HashSet<String>,
}

enum StartOutcome {
    Run,
    Cancelled,
    Stopped,
}

/// Production runner: a bounded worker pool (6 threads) with a queue so at
/// most `MAX_CONCURRENT_INTERPRETER_CALLS` calls run at once, while extra
/// requests wait without spawning unbounded threads.
pub(crate) struct ThreadedInterpreterRunner {
    events: Rc<RefCell<Receiver<InterpreterEvent>>>,
    transport: Arc<dyn InterpreterTransport>,
    queue: RefCell<Option<Sender<InterpreterJob>>>,
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<RunnerState>>,
}

impl ThreadedInterpreterRunner {
    pub(crate) fn new(transport: Arc<dyn InterpreterTransport>) -> Self {
        let (event_sender, event_receiver) = channel();
        let (job_sender, job_receiver) = channel();
        let job_receiver = Arc::new(Mutex::new(job_receiver));
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(RunnerState::default()));
        for index in 0..MAX_CONCURRENT_INTERPRETER_CALLS {
            let transport = Arc::clone(&transport);
            let events = event_sender.clone();
            let stop = Arc::clone(&stop);
            let state = Arc::clone(&state);
            let receiver = Arc::clone(&job_receiver);
            let name = format!("wiki-gui-interpreter-{index}");
            if let Err(error) = thread::Builder::new()
                .name(name.clone())
                .spawn(move || run_worker(receiver, transport, events, stop, state))
            {
                tracing::warn!(
                    worker = %name,
                    error = %error,
                    "cannot spawn interpreter worker thread"
                );
            }
        }
        Self {
            events: Rc::new(RefCell::new(event_receiver)),
            transport,
            queue: RefCell::new(Some(job_sender)),
            stop,
            state,
        }
    }

    fn enqueue(&self, job: InterpreterJob) -> bool {
        let queue = self.queue.borrow();
        match queue.as_ref() {
            Some(sender) => sender.send(job).is_ok(),
            None => false,
        }
    }
}

impl Drop for ThreadedInterpreterRunner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.queue.borrow_mut().take();
        let active: Vec<String> = {
            let mut state = lock_state(&self.state);
            state.pending.clear();
            state.cancelled.clear();
            state.active.drain().collect()
        };
        if active.is_empty() {
            return;
        }
        let transport = Arc::clone(&self.transport);
        let name = "wiki-gui-interpreter-cancel";
        if let Err(error) = thread::Builder::new().name(name.to_owned()).spawn(move || {
            for invocation_id in active {
                if let Err(error) = transport.cancel(&invocation_id) {
                    eprintln!("wiki-gui: interpreter-cancel failed: {}", error.message);
                }
            }
        }) {
            tracing::warn!(
                worker = %name,
                error = %error,
                "cannot spawn interpreter cancel thread"
            );
        }
    }
}

impl InterpreterRunner for ThreadedInterpreterRunner {
    fn is_async(&self) -> bool {
        true
    }

    fn submit(&self, request: InterpreterWorkerRequest) {
        if self.stop.load(Ordering::SeqCst) {
            return;
        }
        let invocation_id = request.request.invocation_id.clone();
        lock_state(&self.state)
            .pending
            .insert(invocation_id.clone());
        if !self.enqueue(InterpreterJob::Embed(request)) {
            lock_state(&self.state).pending.remove(&invocation_id);
        }
    }

    fn submit_copy(&self, request: InterpreterCallRequest) -> bool {
        if self.stop.load(Ordering::SeqCst) {
            return false;
        }
        let invocation_id = request.invocation_id.clone();
        lock_state(&self.state)
            .pending
            .insert(invocation_id.clone());
        if self.enqueue(InterpreterJob::Copy(request)) {
            true
        } else {
            lock_state(&self.state).pending.remove(&invocation_id);
            false
        }
    }

    fn cancel(&self, invocation_id: &str) {
        {
            let mut state = lock_state(&self.state);
            if state.pending.contains(invocation_id) {
                state.cancelled.insert(invocation_id.to_owned());
            }
        }
        let transport = Arc::clone(&self.transport);
        let invocation_id = invocation_id.to_owned();
        let name = "wiki-gui-interpreter-cancel";
        if let Err(error) = thread::Builder::new().name(name.to_owned()).spawn(move || {
            if let Err(error) = transport.cancel(&invocation_id) {
                eprintln!("wiki-gui: interpreter-cancel failed: {}", error.message);
            }
        }) {
            tracing::warn!(
                worker = %name,
                error = %error,
                "cannot spawn interpreter cancel thread"
            );
        }
    }

    fn try_take(&self) -> Option<InterpreterEvent> {
        self.events.borrow().try_recv().ok()
    }
}

fn lock_state(state: &Mutex<RunnerState>) -> std::sync::MutexGuard<'_, RunnerState> {
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn run_worker(
    receiver: Arc<Mutex<Receiver<InterpreterJob>>>,
    transport: Arc<dyn InterpreterTransport>,
    events: Sender<InterpreterEvent>,
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<RunnerState>>,
) {
    loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let job = {
            let guard = receiver
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match guard.recv() {
                Ok(job) => job,
                Err(_) => break,
            }
        };
        let invocation_id = match &job {
            InterpreterJob::Embed(request) => request.request.invocation_id.clone(),
            InterpreterJob::Copy(request) => request.invocation_id.clone(),
        };
        let outcome = begin_job(&state, &stop, &invocation_id);
        let result = match outcome {
            StartOutcome::Run => {
                let request = match &job {
                    InterpreterJob::Embed(request) => &request.request,
                    InterpreterJob::Copy(request) => request,
                };
                let result = call_with_capacity_retry(&transport, request, &stop, &state);
                finish_job(&state, &invocation_id);
                result
            }
            StartOutcome::Cancelled => Err(InterpreterCallError::Cancelled),
            StartOutcome::Stopped => continue,
        };
        if stop.load(Ordering::SeqCst) {
            continue;
        }
        let event = match job {
            InterpreterJob::Embed(request) => InterpreterEvent::Finished {
                owner_id: request.owner_id,
                key: request.key,
                fingerprint: request.fingerprint,
                invocation_id,
                result,
            },
            InterpreterJob::Copy(_) => InterpreterEvent::ExpandedCopyFinished {
                invocation_id,
                result,
            },
        };
        if events.send(event).is_err() {
            break;
        }
    }
}

fn begin_job(state: &Mutex<RunnerState>, stop: &AtomicBool, invocation_id: &str) -> StartOutcome {
    let mut state = lock_state(state);
    if stop.load(Ordering::SeqCst) {
        state.pending.remove(invocation_id);
        state.cancelled.remove(invocation_id);
        return StartOutcome::Stopped;
    }
    if state.cancelled.remove(invocation_id) {
        state.pending.remove(invocation_id);
        return StartOutcome::Cancelled;
    }
    state.active.insert(invocation_id.to_owned());
    StartOutcome::Run
}

fn finish_job(state: &Mutex<RunnerState>, invocation_id: &str) {
    let mut state = lock_state(state);
    state.active.remove(invocation_id);
    state.pending.remove(invocation_id);
    state.cancelled.remove(invocation_id);
}

fn is_capacity_error(error: &InterpreterCallError) -> bool {
    matches!(
        error,
        InterpreterCallError::Failed {
            code,
            contract_code,
            ..
        } if *code == Some(429) || contract_code == "interpreter_capacity"
    )
}

fn is_cancelled(state: &Mutex<RunnerState>, invocation_id: &str) -> bool {
    lock_state(state).cancelled.contains(invocation_id)
}

fn call_with_capacity_retry(
    transport: &Arc<dyn InterpreterTransport>,
    request: &InterpreterCallRequest,
    stop: &AtomicBool,
    state: &Mutex<RunnerState>,
) -> Result<InterpreterCallResult, InterpreterCallError> {
    let mut retries = 0;
    loop {
        if stop.load(Ordering::SeqCst) || is_cancelled(state, &request.invocation_id) {
            return Err(InterpreterCallError::Cancelled);
        }
        match transport.call(request) {
            Err(error) if is_capacity_error(&error) && retries < MAX_CAPACITY_RETRIES => {
                let delay = CAPACITY_RETRY_BASE_DELAY * (1u32 << retries);
                retries += 1;
                if !sleep_unless_cancelled(delay, stop, state, &request.invocation_id) {
                    return Err(InterpreterCallError::Cancelled);
                }
            }
            result => return result,
        }
    }
}

/// Sleeps for `duration` while watching for stop/cancel. Returns false when
/// the call should stop retrying.
fn sleep_unless_cancelled(
    duration: Duration,
    stop: &AtomicBool,
    state: &Mutex<RunnerState>,
    invocation_id: &str,
) -> bool {
    let deadline = std::time::Instant::now() + duration;
    loop {
        if stop.load(Ordering::SeqCst) || is_cancelled(state, invocation_id) {
            return false;
        }
        let now = std::time::Instant::now();
        if now >= deadline {
            return true;
        }
        thread::sleep((deadline - now).min(Duration::from_millis(10)));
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
    use serde_json::json;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;
    use std::time::Instant;

    fn unsupported() -> InterpreterRpcError {
        InterpreterRpcError {
            code: Some(501),
            contract_code: "unsupported".to_owned(),
            message: "unsupported".to_owned(),
            affects_status: false,
        }
    }

    fn ok_result(request: &InterpreterCallRequest) -> InterpreterCallResult {
        InterpreterCallResult {
            invocation_id: request.invocation_id.clone(),
            provider_id: "ab".repeat(32),
            manifest_digest: "cd".repeat(32),
            data: json!({"ok": true}),
            displays: Vec::new(),
            partial: false,
            watermark: None,
        }
    }

    fn embed_request(index: usize) -> InterpreterWorkerRequest {
        InterpreterWorkerRequest {
            owner_id: "p1".to_owned(),
            key: format!("key-{index}"),
            fingerprint: index as u64,
            request: InterpreterCallRequest {
                invocation_id: format!("{index:064x}"),
                provider: "wiki/links".to_owned(),
                input: json!({"id": "p1"}),
                no_cache: false,
            },
        }
    }

    fn wait_event(
        runner: &ThreadedInterpreterRunner,
        timeout: Duration,
    ) -> Option<InterpreterEvent> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(event) = runner.try_take() {
                return Some(event);
            }
            if Instant::now() >= deadline {
                return None;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    struct ConcurrencyTransport {
        active: AtomicUsize,
        max_active: AtomicUsize,
        calls: AtomicUsize,
        delay: Duration,
    }

    impl ConcurrencyTransport {
        fn new(delay: Duration) -> Self {
            Self {
                active: AtomicUsize::new(0),
                max_active: AtomicUsize::new(0),
                calls: AtomicUsize::new(0),
                delay,
            }
        }
    }

    impl InterpreterTransport for ConcurrencyTransport {
        fn list(&self) -> Result<InterpreterList, InterpreterRpcError> {
            Err(unsupported())
        }

        fn describe(&self, _name: &str) -> Result<InterpreterProvider, InterpreterRpcError> {
            Err(unsupported())
        }

        fn call(
            &self,
            request: &InterpreterCallRequest,
        ) -> Result<InterpreterCallResult, InterpreterCallError> {
            let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_active.fetch_max(active, Ordering::SeqCst);
            thread::sleep(self.delay);
            self.active.fetch_sub(1, Ordering::SeqCst);
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(ok_result(request))
        }

        fn cancel(&self, _invocation_id: &str) -> Result<(), InterpreterRpcError> {
            Ok(())
        }

        fn watch(
            &self,
            _request: &InterpreterWatchRequest,
        ) -> Result<InterpreterWatch, InterpreterRpcError> {
            Err(unsupported())
        }
    }

    struct CapacityTransport {
        fail_times: usize,
        attempts: AtomicUsize,
    }

    impl InterpreterTransport for CapacityTransport {
        fn list(&self) -> Result<InterpreterList, InterpreterRpcError> {
            Err(unsupported())
        }

        fn describe(&self, _name: &str) -> Result<InterpreterProvider, InterpreterRpcError> {
            Err(unsupported())
        }

        fn call(
            &self,
            request: &InterpreterCallRequest,
        ) -> Result<InterpreterCallResult, InterpreterCallError> {
            let attempt = self.attempts.fetch_add(1, Ordering::SeqCst) + 1;
            if attempt <= self.fail_times {
                Err(InterpreterCallError::Failed {
                    code: Some(429),
                    contract_code: "interpreter_capacity".to_owned(),
                    message: "busy".to_owned(),
                })
            } else {
                Ok(ok_result(request))
            }
        }

        fn cancel(&self, _invocation_id: &str) -> Result<(), InterpreterRpcError> {
            Ok(())
        }

        fn watch(
            &self,
            _request: &InterpreterWatchRequest,
        ) -> Result<InterpreterWatch, InterpreterRpcError> {
            Err(unsupported())
        }
    }

    struct BlockingTransport {
        started: AtomicBool,
        finished: AtomicBool,
        cancelled: Mutex<Vec<String>>,
        gate: Mutex<bool>,
        gate_changed: std::sync::Condvar,
    }

    impl BlockingTransport {
        fn new() -> Self {
            Self {
                started: AtomicBool::new(false),
                finished: AtomicBool::new(false),
                cancelled: Mutex::new(Vec::new()),
                gate: Mutex::new(false),
                gate_changed: std::sync::Condvar::new(),
            }
        }
    }

    impl InterpreterTransport for BlockingTransport {
        fn list(&self) -> Result<InterpreterList, InterpreterRpcError> {
            Err(unsupported())
        }

        fn describe(&self, _name: &str) -> Result<InterpreterProvider, InterpreterRpcError> {
            Err(unsupported())
        }

        fn call(
            &self,
            _request: &InterpreterCallRequest,
        ) -> Result<InterpreterCallResult, InterpreterCallError> {
            self.started.store(true, Ordering::SeqCst);
            let mut gate = self.gate.lock().unwrap();
            while !*gate {
                gate = self.gate_changed.wait(gate).unwrap();
            }
            self.finished.store(true, Ordering::SeqCst);
            Err(InterpreterCallError::Cancelled)
        }

        fn cancel(&self, invocation_id: &str) -> Result<(), InterpreterRpcError> {
            self.cancelled
                .lock()
                .unwrap()
                .push(invocation_id.to_owned());
            *self.gate.lock().unwrap() = true;
            self.gate_changed.notify_all();
            Ok(())
        }

        fn watch(
            &self,
            _request: &InterpreterWatchRequest,
        ) -> Result<InterpreterWatch, InterpreterRpcError> {
            Err(unsupported())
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
            providers: vec![provider("wiki/links", &"11".repeat(32))],
        };
        let new = InterpreterList {
            watch_epoch: "bb".repeat(32),
            sequence: "0".to_owned(),
            providers: vec![provider("wiki/links", &"22".repeat(32))],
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

    #[test]
    fn threaded_runner_bounds_concurrent_calls_and_queues_the_rest() {
        let transport = Arc::new(ConcurrencyTransport::new(Duration::from_millis(40)));
        let runner = ThreadedInterpreterRunner::new(transport.clone());
        let total = MAX_CONCURRENT_INTERPRETER_CALLS + 6;
        for index in 0..total {
            runner.submit(embed_request(index));
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut finished = 0;
        while finished < total && Instant::now() < deadline {
            match runner.try_take() {
                Some(InterpreterEvent::Finished { result, .. }) => {
                    assert!(result.is_ok(), "call failed: {result:?}");
                    finished += 1;
                }
                Some(other) => panic!("unexpected event: {other:?}"),
                None => thread::sleep(Duration::from_millis(5)),
            }
        }
        assert_eq!(finished, total, "every queued call delivers its result");
        assert_eq!(transport.calls.load(Ordering::SeqCst), total);
        let max_active = transport.max_active.load(Ordering::SeqCst);
        assert!(
            max_active <= MAX_CONCURRENT_INTERPRETER_CALLS,
            "at most {MAX_CONCURRENT_INTERPRETER_CALLS} calls may run at once, saw {max_active}"
        );
        assert!(
            max_active <= 7,
            "the app must stay below its per-app concurrency limit of 8: {max_active}"
        );
    }

    #[test]
    fn capacity_429_is_retried_with_backoff() {
        let transport = Arc::new(CapacityTransport {
            fail_times: 1,
            attempts: AtomicUsize::new(0),
        });
        let runner = ThreadedInterpreterRunner::new(transport.clone());
        runner.submit(embed_request(0));
        let event = wait_event(&runner, Duration::from_secs(5)).expect("finished event");
        let InterpreterEvent::Finished { result, .. } = event else {
            panic!("expected a finished event");
        };
        assert!(result.is_ok(), "the retry succeeds: {result:?}");
        assert_eq!(transport.attempts.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn capacity_429_stops_after_the_retry_cap() {
        let transport = Arc::new(CapacityTransport {
            fail_times: usize::MAX,
            attempts: AtomicUsize::new(0),
        });
        let runner = ThreadedInterpreterRunner::new(transport.clone());
        runner.submit(embed_request(0));
        let event = wait_event(&runner, Duration::from_secs(5)).expect("finished event");
        let InterpreterEvent::Finished { result, .. } = event else {
            panic!("expected a finished event");
        };
        assert!(matches!(
            result,
            Err(InterpreterCallError::Failed {
                code: Some(429),
                ..
            })
        ));
        assert_eq!(
            transport.attempts.load(Ordering::SeqCst),
            MAX_CAPACITY_RETRIES as usize + 1
        );
    }

    #[test]
    fn copy_call_uses_the_background_runner() {
        let transport = Arc::new(ConcurrencyTransport::new(Duration::from_millis(5)));
        let runner = ThreadedInterpreterRunner::new(transport);
        let request = InterpreterCallRequest {
            invocation_id: "ab".repeat(32),
            provider: "wiki/transclude".to_owned(),
            input: json!({"id": "p1", "depth": 3}),
            no_cache: false,
        };
        assert!(runner.submit_copy(request.clone()));
        let event = wait_event(&runner, Duration::from_secs(2)).expect("copy event");
        match event {
            InterpreterEvent::ExpandedCopyFinished {
                invocation_id,
                result,
            } => {
                assert_eq!(invocation_id, request.invocation_id);
                assert!(result.is_ok());
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn dropping_the_runner_cancels_inflight_calls() {
        let transport = Arc::new(BlockingTransport::new());
        let runner = ThreadedInterpreterRunner::new(transport.clone());
        let request = embed_request(0);
        let invocation_id = request.request.invocation_id.clone();
        runner.submit(request);
        let deadline = Instant::now() + Duration::from_secs(2);
        while !transport.started.load(Ordering::SeqCst) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(transport.started.load(Ordering::SeqCst), "call started");
        drop(runner);
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if transport
                .cancelled
                .lock()
                .unwrap()
                .iter()
                .any(|id| id == &invocation_id)
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "drop must send interpreter-cancel for the in-flight invocation"
            );
            thread::sleep(Duration::from_millis(5));
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while !transport.finished.load(Ordering::SeqCst) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(transport.finished.load(Ordering::SeqCst));
    }
}
