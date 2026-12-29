use super::*;

#[test]
fn bootstrap_is_one_time_and_only_verifiers_are_stored() {
    let mut t = Test::new();
    assert!(matches!(
        app::seed_test_app(&mut t.store, &mut t.host, 10_000),
        Err(Error::AlreadyBootstrapped)
    ));
    let (id, credential) = t.issue(read_write());
    let stored = t.store.transaction(|tx| tx.app_by_id(id)).unwrap().unwrap();
    assert_ne!(&stored.verifier, credential.expose_bytes());
    assert_eq!(stored.verifier, credential.verifier());
    assert_eq!(format!("{credential:?}"), "Credential([redacted])");
    assert!(matches!(
        app::issue_app(
            &mut t.store,
            &mut t.host,
            &credential,
            Grants::administrator(),
            1000
        ),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        app::get(
            &mut t.store,
            &mut t.host,
            Credential::from_bytes([99; 32]),
            content()
        ),
        Err(Error::Unauthenticated)
    ));
}

#[test]
fn full_grant_v2_app_is_not_revoked_by_the_legacy_admin_startup_step() {
    let mut t = Test::new();
    let admin = t.admin.clone();
    let admin_id = t
        .store
        .transaction(|tx| Ok(tx.app_by_verifier(admin.verifier())?.map(|app| app.id)))
        .unwrap()
        .unwrap();
    let first = t.create();
    let body_before = t.snapshot();
    let (ordinary_id, ordinary) = t.issue(read_write());

    // A v2 app may legitimately carry read=all, write=all and full wildcard
    // patterns (for example a systemw-style runtime). Startup must not treat
    // that grant shape as a retired bootstrap administrator.
    assert_eq!(app::revoke_legacy_admin_apps(&mut t.store).unwrap(), 0);
    assert!(app::get(&mut t.store, &mut t.host, &admin, content()).is_ok());
    let stored = t
        .store
        .transaction(|tx| tx.app_by_id(admin_id))
        .unwrap()
        .unwrap();
    assert!(!stored.revoked);
    assert_eq!(stored.grants, Grants::administrator());
    // An ordinary app and the Content log are untouched.
    let stored_ordinary = t
        .store
        .transaction(|tx| tx.app_by_id(ordinary_id))
        .unwrap()
        .unwrap();
    assert!(!stored_ordinary.revoked);
    assert_eq!(stored_ordinary.grants, read_write());
    assert_eq!(t.get(&ordinary).content.body, "base");
    assert_eq!(t.snapshot(), body_before);
    assert_eq!(
        t.store.transaction(|tx| Ok(tx.entries()?.len())).unwrap(),
        1
    );
    assert_eq!(first.update_id, t.snapshot().fields[&Field::Body].selected);
    // Repeated runs are idempotent.
    assert_eq!(app::revoke_legacy_admin_apps(&mut t.store).unwrap(), 0);
}

#[test]
fn retry_after_restart_returns_original_result_and_reuse_is_rejected() {
    let mut t = Test::new();
    let admin = t.admin.clone();
    let first = t.create();
    let token = first.view.as_ref().unwrap().edit_token.clone();
    t.save(
        &admin,
        2,
        Command::Edit {
            token: token.clone(),
            fields: body("later"),
        },
    )
    .unwrap();
    t.restart();
    assert_eq!(
        app::save(&mut t.store, &mut t.host, &admin, &create_request(1)).unwrap(),
        first
    );
    assert_eq!(t.count(), 2);
    let changed = request(
        1,
        Command::Create {
            fields: body("changed"),
        },
    );
    assert!(matches!(
        app::save(&mut t.store, &mut t.host, &admin, &changed),
        Err(Error::RequestIdReuse)
    ));
    assert_eq!(t.count(), 2);
}

#[test]
fn reusable_stale_token_keeps_independent_branches_and_invalid_tokens_never_rebase() {
    let mut t = Test::new();
    t.create();
    let admin = t.admin.clone();
    let (_, user) = t.issue(read_write());
    let token = t.get(&user).edit_token;
    t.save(
        &admin,
        2,
        Command::Edit {
            token: token.clone(),
            fields: body("admin branch"),
        },
    )
    .unwrap();
    t.restart();
    t.save(
        &user,
        2,
        Command::Edit {
            token: token.clone(),
            fields: body("old user edit"),
        },
    )
    .unwrap();
    t.save(
        &user,
        3,
        Command::Edit {
            token: token.clone(),
            fields: body("another old edit"),
        },
    )
    .unwrap();
    assert_eq!(t.snapshot().fields[&Field::Body].candidates.len(), 3);
    assert!(matches!(
        t.save(
            &user,
            4,
            Command::Edit {
                token: EditToken::from([99; 32]),
                fields: body("bad")
            }
        ),
        Err(Error::TokenExpired)
    ));
    let mut wrong_content = request(
        5,
        Command::Edit {
            token: token.clone(),
            fields: body("bad"),
        },
    );
    wrong_content.content_id = ContentId([2; 32]);
    assert!(matches!(
        app::save(&mut t.store, &mut t.host, &user, &wrong_content),
        Err(Error::InvalidToken)
    ));
    assert_eq!(t.count(), 4);
}

#[test]
fn write_only_uses_delegated_token_without_read_or_management_access() {
    let mut t = Test::new();
    let first = t.create();
    let (_, writer) = t.issue(Grants {
        write: Some(Filter::All),
        ..Grants::default()
    });
    let token = first.view.unwrap().edit_token;
    let saved = t
        .save(
            &writer,
            1,
            Command::Edit {
                token: token.clone(),
                fields: body("write only"),
            },
        )
        .unwrap();
    assert!(saved.view.is_none());
    assert!(matches!(
        app::get(&mut t.store, &mut t.host, &writer, content()),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        app::get_conflicts(&mut t.store, &mut t.host, &writer, content()),
        Err(Error::NotFound)
    ));
    let (_, none) = t.issue(Grants::default());
    assert!(matches!(
        t.save(
            &none,
            1,
            Command::Edit {
                token: token.clone(),
                fields: body("unauthorized")
            }
        ),
        Err(Error::Forbidden)
    ));
    let (_, creator) = t.issue(Grants {
        write: Some(Filter::All),
        ..Grants::default()
    });
    let mut create = create_request(1);
    create.content_id = ContentId([2; 32]);
    assert!(
        app::save(&mut t.store, &mut t.host, &creator, &create)
            .unwrap()
            .view
            .is_none()
    );
}

#[test]
fn retry_redacts_revoked_read_and_current_out_of_scope_content() {
    let mut t = Test::new();
    t.create();
    let admin = t.admin.clone();
    let (user_id, user) = t.issue(Grants {
        read: Some(wiki()),
        write: Some(wiki()),
        ..Grants::default()
    });
    let token = t.get(&user).edit_token;
    let req = request(
        1,
        Command::Edit {
            token: token.clone(),
            fields: body("user saved"),
        },
    );
    let saved = app::save(&mut t.store, &mut t.host, &user, &req).unwrap();
    assert!(saved.view.is_some());
    app::change_grants(
        &mut t.store,
        t.host.now,
        Actor::Owner,
        user_id,
        Grants {
            write: Some(wiki()),
            ..Grants::default()
        },
        false,
        None,
    )
    .unwrap();
    assert!(
        app::save(&mut t.store, &mut t.host, &user, &req)
            .unwrap()
            .view
            .is_none()
    );
    app::change_grants(
        &mut t.store,
        t.host.now,
        Actor::Owner,
        user_id,
        Grants {
            read: Some(wiki()),
            write: Some(wiki()),
            ..Grants::default()
        },
        false,
        None,
    )
    .unwrap();
    let current = t.get(&admin).edit_token;
    t.host.now += 1;
    t.save(
        &admin,
        2,
        Command::Edit {
            token: current.clone(),
            fields: BTreeMap::from([(Field::Kind("wiki".into()), Value::Kind(false))]),
        },
    )
    .unwrap();
    let retry = app::save(&mut t.store, &mut t.host, &user, &req).unwrap();
    assert_eq!(retry.update_id, saved.update_id);
    assert!(retry.view.is_none());
    app::change_grants(
        &mut t.store,
        t.host.now,
        Actor::Owner,
        user_id,
        read_write(),
        true,
        None,
    )
    .unwrap();
    assert!(matches!(
        app::save(&mut t.store, &mut t.host, &user, &req),
        Err(Error::Unauthenticated)
    ));
    let (_, expires) = t.issue(read_write());
    t.host.now = 1000;
    assert!(matches!(
        app::get(&mut t.store, &mut t.host, &expires, content()),
        Err(Error::Unauthenticated)
    ));
}

#[test]
fn write_filters_check_before_and_after_with_current_kinds() {
    let mut t = Test::new();
    t.create();
    let admin = t.admin.clone();
    let (_, user) = t.issue(Grants {
        read: Some(wiki()),
        write: Some(wiki()),
        ..Grants::default()
    });
    let token = t.get(&user).edit_token;
    t.host.now += 1;
    let remove = BTreeMap::from([(Field::Kind("wiki".into()), Value::Kind(false))]);
    assert!(matches!(
        t.save(
            &user,
            1,
            Command::Edit {
                token: token.clone(),
                fields: remove.clone()
            }
        ),
        Err(Error::Forbidden)
    ));
    assert_eq!(t.count(), 1);
    t.save(
        &admin,
        2,
        Command::Edit {
            token: token.clone(),
            fields: remove,
        },
    )
    .unwrap();
    assert!(matches!(
        t.save(
            &user,
            2,
            Command::Edit {
                token: token.clone(),
                fields: body("stale but now outside filter")
            }
        ),
        Err(Error::Forbidden)
    ));
    assert_eq!(t.count(), 2);
    let req = request(
        3,
        Command::Create {
            fields: body("no allowed kind"),
        },
    );
    let req = SaveRequest {
        content_id: ContentId([3; 32]),
        ..req
    };
    assert!(matches!(
        app::save(&mut t.store, &mut t.host, &user, &req),
        Err(Error::Forbidden)
    ));
}

#[test]
fn kind_conflicts_are_hidden_and_cannot_be_changed_by_general_apps() {
    let mut t = Test::new();
    let token = t.create().view.unwrap().edit_token;
    let admin = t.admin.clone();
    t.save(
        &admin,
        2,
        Command::Edit {
            token: token.clone(),
            fields: BTreeMap::from([(Field::Kind("wiki".into()), Value::Kind(false))]),
        },
    )
    .unwrap();
    t.save(
        &admin,
        3,
        Command::Edit {
            token: token.clone(),
            fields: BTreeMap::from([(Field::Kind("wiki".into()), Value::Kind(true))]),
        },
    )
    .unwrap();
    let (_, user) = t.issue(Grants {
        read: Some(wiki()),
        write: Some(wiki()),
        ..Grants::default()
    });
    let view = t.get(&user);
    assert!(view.conflicts.is_empty());
    let conflicts = app::get_conflicts(&mut t.store, &mut t.host, &user, content()).unwrap();
    assert!(
        !conflicts
            .candidates
            .contains_key(&Field::Kind("wiki".into()))
    );
    assert!(matches!(
        t.save(
            &user,
            1,
            Command::Edit {
                token: view.edit_token.clone(),
                fields: BTreeMap::from([(Field::Kind("wiki".into()), Value::Kind(true))])
            }
        ),
        Err(Error::Forbidden)
    ));
    t.save(
        &user,
        2,
        Command::Edit {
            token: view.edit_token.clone(),
            fields: body("body is allowed"),
        },
    )
    .unwrap();
    assert!(
        t.get(&admin)
            .conflicts
            .contains(&Field::Kind("wiki".into()))
    );
}

#[test]
fn selects_attribute_and_kind_from_fixed_candidates() {
    use harmion_protocol::FieldSelection;
    let mut t = Test::new();
    let token = t.create().view.unwrap().edit_token;
    let admin = t.admin.clone();
    let attribute = Field::Attribute {
        namespace: "wiki".into(),
        key: "title".into(),
    };
    let kind = Field::Kind("wiki".into());
    let absent = t
        .save(
            &admin,
            2,
            Command::Edit {
                token: token.clone(),
                fields: BTreeMap::from([
                    (attribute.clone(), Value::Absent),
                    (kind.clone(), Value::Kind(false)),
                ]),
            },
        )
        .unwrap();
    let present = t
        .save(
            &admin,
            3,
            Command::Edit {
                token: token.clone(),
                fields: BTreeMap::from([
                    (attribute.clone(), Value::Attribute(AttributeValue::Null)),
                    (kind.clone(), Value::Kind(true)),
                ]),
            },
        )
        .unwrap();
    let inspect = app::inspect(&mut t.store, &mut t.host, Actor::Owner, content()).unwrap();
    let late = t
        .save(
            &admin,
            4,
            Command::Edit {
                token: token.clone(),
                fields: BTreeMap::from([(
                    attribute.clone(),
                    Value::Attribute(AttributeValue::String("late".into())),
                )]),
            },
        )
        .unwrap();
    let command = Command::Select {
        token: inspect.view.edit_token.clone(),
        selections: [attribute.clone(), kind.clone()]
            .into_iter()
            .map(|field| {
                (
                    field,
                    FieldSelection {
                        version: absent.update_id,
                        replaces: BTreeSet::from([absent.update_id, present.update_id]),
                    },
                )
            })
            .collect(),
    };
    let encoded = harmion_protocol::encode_save_request(&request(5, command.clone())).unwrap();
    assert_eq!(
        harmion_protocol::decode_save_request(&encoded).unwrap(),
        request(5, command.clone())
    );
    let (_, regular) = t.issue(read_write());
    assert!(matches!(
        t.save(&regular, 5, command.clone()),
        Err(Error::Forbidden)
    ));
    let resolution = t.save(&admin, 5, command.clone()).unwrap();
    assert_eq!(t.save(&admin, 5, command).unwrap(), resolution);
    let snapshot = t.snapshot();
    assert!(!snapshot.content.kinds.contains("wiki"));
    assert_eq!(snapshot.fields[&kind].candidates.len(), 1);
    assert!(
        snapshot.fields[&attribute]
            .candidates
            .iter()
            .any(|candidate| {
                candidate.value == Value::Absent
                    && candidate.versions.contains(&resolution.update_id)
            })
    );
    assert!(
        snapshot.fields[&attribute]
            .candidates
            .iter()
            .any(|candidate| { candidate.versions.contains(&late.update_id) })
    );
}

#[test]
fn merge_base_is_scoped_to_the_fixed_owner_snapshot_and_reports_ambiguity() {
    use harmion_protocol::resolution::{MergeInput, MergeInputRequest, MergePart};
    let mut t = Test::new();
    let root = t.create();
    let initial = root.view.unwrap().edit_token;
    let admin = t.admin.clone();
    let a = t
        .save(
            &admin,
            2,
            Command::Edit {
                token: initial.clone(),
                fields: body("A"),
            },
        )
        .unwrap();
    let b = t
        .save(
            &admin,
            3,
            Command::Edit {
                token: initial.clone(),
                fields: body("B"),
            },
        )
        .unwrap();
    let first = app::inspect(&mut t.store, &mut t.host, Actor::Owner, content()).unwrap();
    let resolve = |value: &str| Command::Resolve {
        token: first.view.edit_token.clone(),
        changes: BTreeMap::from([(
            Field::Body,
            Change {
                value: Value::Body(value.into()),
                replaces: BTreeSet::from([a.update_id, b.update_id]),
            },
        )]),
    };
    let x = t.save(&admin, 4, resolve("X")).unwrap();
    let y = t.save(&admin, 5, resolve("Y")).unwrap();
    let saved = app::inspect(&mut t.store, &mut t.host, Actor::Owner, content()).unwrap();
    let request = MergeInputRequest {
        content: content(),
        token: saved.view.edit_token.clone(),
        left: x.update_id,
        right: y.update_id,
        part: MergePart::Base(None),
    };
    let (_, user) = t.issue(read_write());
    assert!(matches!(
        app::merge_input(&mut t.store, &user, t.host.now, request.clone()),
        Err(Error::Forbidden)
    ));
    assert!(
        matches!(app::merge_input(&mut t.store, Actor::Owner, t.host.now, request.clone()).unwrap(),
        MergeInput::ChooseBase { versions } if versions.iter().cloned().collect::<BTreeSet<_>>() ==
        [a.update_id, b.update_id].into_iter().map(|id| harmion_protocol::hex(&id.0)).collect())
    );
    let choose = |version| MergeInputRequest {
        part: MergePart::Base(Some(version)),
        ..request.clone()
    };
    assert!(
        matches!(app::merge_input(&mut t.store, Actor::Owner, t.host.now, choose(a.update_id)).unwrap(),
        MergeInput::Body { text, .. } if text == "A")
    );
    assert!(matches!(
        app::merge_input(
            &mut t.store,
            Actor::Owner,
            t.host.now,
            choose(root.update_id)
        ),
        Err(Error::InvalidRequest)
    ));
    assert!(matches!(
        app::merge_input(
            &mut t.store,
            Actor::Owner,
            t.host.now,
            MergeInputRequest {
                token: first.view.edit_token.clone(),
                ..request.clone()
            }
        ),
        Err(Error::InvalidRequest)
    ));
}

#[test]
fn resolution_only_replaces_explicit_candidates_and_leaves_late_edits() {
    let mut t = Test::new();
    let token = t.create().view.unwrap().edit_token;
    let admin = t.admin.clone();
    let a = t
        .save(
            &admin,
            2,
            Command::Edit {
                token: token.clone(),
                fields: body("A"),
            },
        )
        .unwrap();
    let b = t
        .save(
            &admin,
            3,
            Command::Edit {
                token: token.clone(),
                fields: body("B"),
            },
        )
        .unwrap();
    let conflicts = app::get_conflicts(&mut t.store, &mut t.host, &admin, content()).unwrap();
    let before_late = t.get(&admin).edit_token;
    let late = t
        .save(
            &admin,
            4,
            Command::Edit {
                token: before_late,
                fields: body("late"),
            },
        )
        .unwrap();
    let changes = BTreeMap::from([(
        Field::Body,
        Change {
            value: Value::Body("resolved".into()),
            replaces: BTreeSet::from([a.update_id, b.update_id]),
        },
    )]);
    let resolved = t
        .save(
            &admin,
            5,
            Command::Resolve {
                token: conflicts.view.edit_token.clone(),
                changes,
            },
        )
        .unwrap();
    let snapshot = t.snapshot();
    let heads: BTreeSet<_> = snapshot.fields[&Field::Body]
        .candidates
        .iter()
        .flat_map(|c| c.versions.iter().copied())
        .collect();
    assert_eq!(heads, BTreeSet::from([late.update_id, resolved.update_id]));
    let unknown = BTreeMap::from([(
        Field::Body,
        Change {
            value: Value::Body("bad".into()),
            replaces: BTreeSet::from([late.update_id]),
        },
    )]);
    assert!(matches!(
        t.save(
            &admin,
            6,
            Command::Resolve {
                token: conflicts.view.edit_token.clone(),
                changes: unknown
            }
        ),
        Err(Error::InvalidRequest)
    ));
    assert!(matches!(
        t.save(
            &admin,
            7,
            Command::Resolve {
                token: token.clone(),
                changes: BTreeMap::new()
            }
        ),
        Err(Error::InvalidToken)
    ));
}

#[test]
fn deletion_stale_edit_keep_and_restore_preserve_management_boundaries() {
    let mut t = Test::new();
    let token = t.create().view.unwrap().edit_token;
    let admin = t.admin.clone();
    let (_, user) = t.issue(read_write());
    t.save(&user, 1, Command::Delete { token }).unwrap();
    assert!(matches!(
        app::get(&mut t.store, &mut t.host, &admin, content()),
        Err(Error::NotFound)
    ));
    let inspect = app::inspect(&mut t.store, &mut t.host, Actor::Owner, content()).unwrap();
    assert!(inspect.deleted);
    assert!(matches!(
        t.save(
            &user,
            2,
            Command::Restore {
                token: inspect.view.edit_token.clone(),
                fields: body("not admin")
            }
        ),
        Err(Error::Forbidden)
    ));
    t.save(
        &admin,
        2,
        Command::Restore {
            token: inspect.view.edit_token.clone(),
            fields: body("restored"),
        },
    )
    .unwrap();
    assert!(t.snapshot().content.attributes.is_empty());
    assert!(t.snapshot().content.kinds.is_empty());
    let current = t.get(&admin).edit_token;
    t.save(
        &admin,
        3,
        Command::Delete {
            token: current.clone(),
        },
    )
    .unwrap();
    t.save(
        &user,
        3,
        Command::Edit {
            token: current.clone(),
            fields: body("late edit"),
        },
    )
    .unwrap();
    assert_eq!(t.snapshot().life, Life::Conflict);
    let conflict = app::inspect(&mut t.store, &mut t.host, Actor::Owner, content()).unwrap();
    assert!(matches!(
        t.save(
            &user,
            4,
            Command::Delete {
                token: conflict.view.edit_token.clone()
            }
        ),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        t.save(
            &user,
            5,
            Command::Keep {
                token: conflict.view.edit_token.clone()
            }
        ),
        Err(Error::Forbidden)
    ));
    t.save(
        &admin,
        4,
        Command::Keep {
            token: conflict.view.edit_token.clone(),
        },
    )
    .unwrap();
    assert_eq!(t.snapshot().life, Life::Live);
}

#[test]
fn request_result_failure_rolls_back_update_token_and_result() {
    let mut t = Test::new();
    let admin = t.admin.clone();
    let db = rusqlite::Connection::open(t.path.join("node.db")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_result BEFORE INSERT ON request_results BEGIN SELECT RAISE(ABORT, 'injected result failure'); END;").unwrap();
    assert!(app::save(&mut t.store, &mut t.host, &admin, &create_request(1)).is_err());
    assert_eq!(t.count(), 0);
    let tokens: i64 = db
        .query_row("SELECT count(*) FROM edit_tokens", [], |r| r.get(0))
        .unwrap();
    assert_eq!(tokens, 0);
    let indexed: i64 = db
        .query_row("SELECT count(*) FROM search_contents", [], |r| r.get(0))
        .unwrap();
    assert_eq!(indexed, 0);
    db.execute_batch("DROP TRIGGER fail_result").unwrap();
    t.create();
    assert_eq!(t.count(), 1);
}

#[test]
fn synchronized_content_does_not_transfer_credentials_tokens_or_request_results() {
    use harmion_node::replication;
    let mut t = Test::new();
    let admin = t.admin.clone();
    let original = t.create();
    let token = original.view.unwrap().edit_token;
    let remote_id = Identity {
        node: NodeId([2; 32]),
        epoch: LogEpoch([2; 32]),
        ..identity()
    };
    let mut remote = SqliteStore::open(t.path.join("remote.db"), remote_id).unwrap();
    let (remote_app, remote_admin) = app::seed_test_app(&mut remote, &mut t.host, 10_000).unwrap();
    let page = t
        .store
        .transaction(|tx| {
            let high = replication::high(tx)?;
            replication::page(tx, identity().epoch, 0, high)
        })
        .unwrap();
    remote
        .transaction(|tx| replication::receive(tx, identity().node, &page))
        .unwrap();
    assert!(matches!(
        app::get(&mut remote, &mut t.host, &admin, content()),
        Err(Error::Unauthenticated)
    ));
    assert!(remote.transaction(|tx| tx.token(&token)).unwrap().is_none());
    assert!(
        remote
            .transaction(|tx| tx.request(remote_app, RequestId([1; 32])))
            .unwrap()
            .is_none()
    );
    let req = request(
        1,
        Command::Edit {
            token: token.clone(),
            fields: body("cannot migrate token"),
        },
    );
    assert!(matches!(
        app::save(&mut remote, &mut t.host, &remote_admin, &req),
        Err(Error::TokenExpired)
    ));
    let remote_token = app::get(&mut remote, &mut t.host, &remote_admin, content())
        .unwrap()
        .edit_token;
    let req = request(
        1,
        Command::Edit {
            token: remote_token,
            fields: body("remote branch"),
        },
    );
    app::save(&mut remote, &mut t.host, &remote_admin, &req).unwrap();
    let page = remote
        .transaction(|tx| {
            let high = replication::high(tx)?;
            replication::page(tx, remote_id.epoch, 0, high)
        })
        .unwrap();
    t.store
        .transaction(|tx| replication::receive(tx, remote_id.node, &page))
        .unwrap();
    let admin = t.admin.clone();
    t.save(
        &admin,
        2,
        Command::Edit {
            token: token.clone(),
            fields: body("old local edit"),
        },
    )
    .unwrap();
    assert_eq!(t.snapshot().fields[&Field::Body].candidates.len(), 2);
}

#[test]
fn delete_requires_an_edit_or_manage_token() {
    let mut t = Test::new();
    let admin = t.admin.clone();
    let token = t.create().view.unwrap().edit_token;
    // Two edits from one basis leave a body conflict, so `get_conflicts` hands
    // out a Resolve-purpose token.
    t.save(
        &admin,
        2,
        Command::Edit {
            token: token.clone(),
            fields: body("A"),
        },
    )
    .unwrap();
    t.save(
        &admin,
        3,
        Command::Edit {
            token,
            fields: body("B"),
        },
    )
    .unwrap();
    let resolve = app::get_conflicts(&mut t.store, &mut t.host, &admin, content())
        .unwrap()
        .view
        .edit_token;
    assert!(matches!(
        t.save(&admin, 4, Command::Delete { token: resolve }),
        Err(Error::InvalidToken)
    ));
    // An ordinary Edit token still deletes.
    let edit = t.get(&admin).edit_token;
    t.save(&admin, 5, Command::Delete { token: edit }).unwrap();
    assert!(t.snapshot().life == Life::Deleted);
}
