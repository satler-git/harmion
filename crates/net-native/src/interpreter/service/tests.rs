use super::*;

#[test]
fn provider_queue_is_bounded() {
    let (tx, _rx) = mpsc::channel(PROVIDER_QUEUE_DEPTH);
    for _ in 0..PROVIDER_QUEUE_DEPTH {
        tx.try_send(ProviderCommand::Close).unwrap();
    }
    assert!(
        tx.try_send(ProviderCommand::Close).is_err(),
        "a Provider that does not read must not grow its queue"
    );
}

#[test]
fn name_narrowing_closes_only_disallowed_sessions() {
    let service = Service::new();
    let app = AppId([1; 32]);
    let allowed = ProviderId([2; 32]);
    let denied = ProviderId([3; 32]);
    let (allowed_tx, mut allowed_rx) = mpsc::channel(PROVIDER_QUEUE_DEPTH);
    let (denied_tx, mut denied_rx) = mpsc::channel(PROVIDER_QUEUE_DEPTH);
    {
        let mut inner = service.lock().unwrap();
        inner.sessions.attach(allowed, app, 1);
        inner.sessions.attach(denied, app, 2);
        inner
            .senders
            .insert(allowed, SenderEntry { tx: allowed_tx });
        inner.senders.insert(denied, SenderEntry { tx: denied_tx });
    }
    let grants = Grants {
        provide: true,
        provide_names: ["allowed/name".to_string()].into(),
        ..Grants::default()
    };
    service.app_changed(app, &grants, false, &[denied]);
    {
        let inner = service.lock().unwrap();
        assert!(inner.sessions.is_connected(allowed));
        assert!(!inner.sessions.is_connected(denied));
    }
    assert!(matches!(denied_rx.try_recv(), Ok(ProviderCommand::Close)));
    assert!(allowed_rx.try_recv().is_err());

    service.app_changed(app, &Grants::default(), false, &[]);
    assert!(!service.lock().unwrap().sessions.is_connected(allowed));
    assert!(matches!(allowed_rx.try_recv(), Ok(ProviderCommand::Close)));
}
