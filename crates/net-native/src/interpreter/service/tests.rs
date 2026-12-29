use super::*;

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
    let (sequence, changed) = inner.visible_state(caller, &patterns, 0);
    assert!(changed);
    assert_eq!(sequence, 1);
    // An invisible provider's registration must not leak a visible change.
    inner.record_event(WatchEventKind::Provider {
        owner_app: other,
        name: "ledger/a".into(),
        was_approved: false,
        is_approved: true,
    });
    let (sequence, changed) = inner.visible_state(caller, &patterns, 1);
    assert!(!changed);
    assert_eq!(sequence, 1);
    // The caller's own call_patterns change is visible.
    inner.record_event(WatchEventKind::AppGrants { app: caller });
    let (sequence, changed) = inner.visible_state(caller, &patterns, 1);
    assert!(changed);
    assert_eq!(sequence, 3);
}
