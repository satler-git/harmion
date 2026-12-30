use super::*;
use serde_json::json;
use std::sync::{Condvar, Mutex as StdMutex};
use tokio::sync::{mpsc, oneshot, watch};

#[test]
fn buffer_budget_reservations_are_released_on_drop() {
    let budget = Arc::new(BufferBudget::new(8));
    let first = budget.try_reserve(5).expect("within budget");
    assert!(
        budget.try_reserve(4).is_none(),
        "8 byte budget must reject 5+4"
    );
    let second = budget.try_reserve(3).expect("exact budget");
    drop(first);
    assert!(budget.try_reserve(5).is_some());
    drop(second);
    assert_eq!(budget.used.load(Ordering::Acquire), 0);
}

#[test]
fn watch_events_filter_invisible_provider_activity() {
    let inner = Inner::new("00".repeat(32));
    let caller = AppId([1; 32]);
    let other = AppId([2; 32]);
    let patterns = vec!["wiki/*".to_owned()];
    let mut inner = inner;
    inner.record_event(WatchEventKind::Provider {
        owner_app: other,
        name: "wiki/a".into(),
        was_approved: false,
        is_approved: true,
    });
    let state = inner.visible_state(caller, &patterns, 0);
    assert!(state.changed);
    assert!(!state.reset_required);
    assert_eq!(state.sequence, 1);
    // An invisible provider's registration must not leak a visible change.
    inner.record_event(WatchEventKind::Provider {
        owner_app: other,
        name: "ledger/a".into(),
        was_approved: false,
        is_approved: true,
    });
    let state = inner.visible_state(caller, &patterns, 1);
    assert!(!state.changed);
    assert_eq!(state.sequence, 1);
    // The caller's own call_patterns change is visible.
    inner.record_event(WatchEventKind::AppGrants { app: caller });
    let state = inner.visible_state(caller, &patterns, 1);
    assert!(state.changed);
    assert_eq!(state.sequence, 2);
}

#[test]
fn watch_history_overflow_marks_old_cursors_for_reset() {
    let mut inner = Inner::new("00".repeat(32));
    let caller = AppId([1; 32]);
    let other = AppId([2; 32]);
    let patterns = vec!["wiki/*".to_owned()];
    for index in 0..=WATCH_HISTORY_LIMIT {
        inner.record_event(WatchEventKind::Provider {
            owner_app: other,
            name: format!("ledger/{index}"),
            was_approved: false,
            is_approved: true,
        });
    }
    // Invisible events still consume global history; an unobserved cursor must
    // reset rather than silently skip a gap.
    let state = inner.visible_state(caller, &patterns, 0);
    assert!(state.reset_required);
}

#[tokio::test]
async fn control_channel_is_separate_from_a_full_invocation_queue() {
    let service = Service::new();
    let (commands_tx, mut commands_rx) = mpsc::channel(PROVIDER_QUEUE_DEPTH);
    let (control_tx, mut control_rx) = mpsc::channel(PROVIDER_CONTROL_DEPTH);
    let (abort_tx, _abort_rx) = watch::channel(false);
    {
        let mut inner = service.lock().unwrap();
        inner.connections.insert(
            ConnectionId(1),
            ProviderQueues {
                commands: commands_tx.clone(),
                control: control_tx,
                abort: abort_tx,
            },
        );
    }
    for index in 0..PROVIDER_QUEUE_DEPTH {
        commands_tx
            .try_send(ProviderCommand::Send(json!({"invoke": index})))
            .unwrap();
    }
    assert!(commands_tx.try_send(ProviderCommand::Close).is_err());
    let message = json!({"method": wire::RPC_CANCEL});
    service
        .send_control(ConnectionId(1), ProviderCommand::Send(message.clone()))
        .await;
    match control_rx.recv().await.unwrap() {
        ProviderCommand::Send(value) => assert_eq!(value, message),
        ProviderCommand::Close => panic!("expected cancel notification"),
    }
    // The invocation queue is untouched by the control notification.
    assert!(commands_rx.try_recv().is_ok());
}

#[tokio::test]
async fn control_send_failure_force_closes_and_fails_inflight_calls() {
    let service = Service::new();
    let app = AppId([1; 32]);
    let provider = ProviderId([9; 32]);
    let digest = "aa".repeat(32);
    let call_id = CallId([1; 32]);
    let invocation_id = InvocationId([2; 32]);
    let (connection, generation) = {
        let mut inner = service.lock().unwrap();
        let connection = inner.sessions.open_connection(app, 0);
        let attached = inner
            .sessions
            .attach(connection.id, provider, &digest, 0)
            .unwrap();
        (connection.id, attached.session.generation)
    };
    let (waiter_tx, waiter_rx) = oneshot::channel();
    {
        let mut inner = service.lock().unwrap();
        inner
            .invocations
            .begin(
                ActiveInvocation {
                    call_id,
                    invocation_id,
                    app,
                    provider,
                    name: "wiki/a".into(),
                    generation,
                    manifest_digest: digest.clone(),
                    started_at: 0,
                    deadline: i64::MAX,
                },
                8,
            )
            .unwrap();
        *inner.generation_calls.entry(generation).or_insert(0) += 1;
        inner.waiters.insert(call_id, waiter_tx);
    }
    let (commands_tx, _commands_rx) = mpsc::channel(PROVIDER_QUEUE_DEPTH);
    let (control_tx, _control_rx) = mpsc::channel(PROVIDER_CONTROL_DEPTH);
    for _ in 0..PROVIDER_CONTROL_DEPTH {
        control_tx.try_send(ProviderCommand::Close).unwrap();
    }
    let (abort_tx, mut abort_rx) = watch::channel(false);
    {
        let mut inner = service.lock().unwrap();
        inner.connections.insert(
            connection,
            ProviderQueues {
                commands: commands_tx,
                control: control_tx,
                abort: abort_tx,
            },
        );
    }
    service
        .send_control_with_timeout(
            connection,
            ProviderCommand::Send(json!({"method": wire::RPC_CANCEL})),
            Duration::from_millis(10),
        )
        .await;
    assert!(matches!(waiter_rx.await.unwrap(), Outcome::Unavailable));
    assert!(abort_rx.changed().await.is_ok());
    assert!(*abort_rx.borrow());
    let inner = service.lock().unwrap();
    assert!(!inner.connections.contains_key(&connection));
    assert!(inner.invocations.get(call_id).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chunked_verification_releases_lock_and_holds_budget_until_done() {
    let service = Arc::new(Service::new());
    let app = AppId([1; 32]);
    let provider = ProviderId([9; 32]);
    let digest = "aa".repeat(32);
    let call_id = CallId([1; 32]);
    let invocation_id = InvocationId([2; 32]);
    let (connection, generation) = {
        let mut inner = service.lock().unwrap();
        let connection = inner.sessions.open_connection(app, 0);
        let attached = inner
            .sessions
            .attach(connection.id, provider, &digest, 0)
            .unwrap();
        (connection.id, attached.session.generation)
    };
    let envelope = json!({
        "status": "ok",
        "data": {"blob": "z".repeat(1024 * 1024)},
        "displays": [],
    });
    let text = serde_json::to_string(&envelope).unwrap();
    let chunks = wire::split_result_chunks(&text).unwrap();
    let chunk_count = chunks.len() as u64;
    let payloads: Vec<String> = chunks.into_iter().map(str::to_owned).collect();
    let total = text.len() as u64;
    let sha = harmion_protocol::hex(&harmion_protocol::owner::args_hash(text.as_bytes()));
    let (waiter_tx, waiter_rx) = oneshot::channel();
    {
        let mut inner = service.lock().unwrap();
        inner
            .invocations
            .begin(
                ActiveInvocation {
                    call_id,
                    invocation_id,
                    app,
                    provider,
                    name: "wiki/a".into(),
                    generation,
                    manifest_digest: digest,
                    started_at: 0,
                    deadline: i64::MAX,
                },
                8,
            )
            .unwrap();
        *inner.generation_calls.entry(generation).or_insert(0) += 1;
        inner.waiters.insert(call_id, waiter_tx);
        let reservation = service.budget.try_reserve(text.len()).unwrap();
        inner.assemblies.insert(
            call_id,
            Assembly {
                total_bytes: total,
                chunks: chunk_count,
                payloads,
                received_bytes: total,
                _reservation: reservation,
            },
        );
    }

    #[derive(Default)]
    struct Gate {
        state: StdMutex<(bool, bool)>,
        changed: Condvar,
    }
    let gate = Arc::new(Gate::default());
    {
        let gate = Arc::clone(&gate);
        *service.verify_hook.lock().unwrap() = Some(Arc::new(move || {
            let mut state = gate.state.lock().unwrap();
            state.0 = true;
            gate.changed.notify_all();
            while !state.1 {
                state = gate.changed.wait(state).unwrap();
            }
        }));
    }
    let finish = {
        let service = Arc::clone(&service);
        tokio::spawn(async move {
            service
                .finish_chunked(
                    connection,
                    call_id,
                    json!({"chunked": true, "total_bytes": total, "sha256": sha}),
                )
                .await;
        })
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if gate.state.lock().unwrap().0 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "verification hook was not entered"
        );
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    // Verification runs without the global mutex, and the 64 MiB reservation
    // stays charged until parsing and validation have completed.
    {
        let inner = service
            .inner
            .try_lock()
            .expect("global interpreter mutex must be released during verification");
        assert!(inner.processing.contains(&call_id));
        assert_eq!(service.budget.used.load(Ordering::Acquire), text.len());
    }
    {
        let mut state = gate.state.lock().unwrap();
        state.1 = true;
        gate.changed.notify_all();
    }
    finish.await.unwrap();
    assert!(matches!(waiter_rx.await.unwrap(), Outcome::Success(_)));
    assert_eq!(service.budget.used.load(Ordering::Acquire), 0);
}
