use nx_desktop::remote_notices::*;
use nx_win::WindowId;
const BASE: i64 = 116444736000000000;
fn scope(device: &str) -> Scope {
    Scope {
        host: "desktop".into(),
        device: device.into(),
        pairing: 1,
        account: "a".into(),
    }
}
fn grant(app: &str) -> Grant {
    Grant {
        generation: 1,
        apps: vec![app.into()],
    }
}
fn hub() -> NoticeHub {
    let mut h = NoticeHub::default();
    h.configure(
        true,
        vec!["Widget".into(), "Other".into(), r"C:\private\secret".into()],
        0,
    );
    h.authorize(scope("one"), grant("Widget"), 0);
    h
}
fn row(id: i64, ts: i64) -> Metadata {
    Metadata {
        arrival: BASE + ts * 10000,
        id,
        handler: r"C:\private\token\widget.exe".into(),
        display_name: Some("private title and raw message".into()),
        origin: None,
    }
}
fn cursor(page: &Page) -> Query {
    Query {
        epoch: Some(page.epoch.clone()),
        after: Some(page.next.clone()),
        limit: None,
    }
}
fn start(h: &mut NoticeHub, s: &Scope) -> Query {
    cursor(&h.query(s, &Query::default(), 0, 32000).unwrap())
}
fn visible(created_filetime: u64) -> Visible {
    Visible {
        app: "Widget".into(),
        window: WindowId {
            hwnd: 12,
            pid: 3,
            created_filetime,
        },
    }
}
#[test]
fn timer_without_viewers_filters_and_never_serializes_source_metadata() {
    let s = scope("one");
    let mut h = NoticeHub::default();
    h.tick_with(0, &[], |_, _| panic!());
    h.configure(true, vec!["Widget".into()], 0);
    h.tick_with(0, &[], |_, _| panic!());
    h.authorize(s.clone(), grant("Widget"), 0);
    let q = start(&mut h, &s);
    h.tick_with(1000, &[], |after, _| {
        assert_eq!(after, (BASE, i64::MAX));
        vec![
            row(1, 0),
            row(2, 10),
            row(2, 11),
            Metadata {
                handler: "other.exe".into(),
                ..row(3, 12)
            },
        ]
    });
    h.tick_with(1100, &[], |_, _| panic!());
    let p = h.query(&s, &q, 1100, 32000).unwrap();
    assert_eq!(p.events.len(), 1);
    let e = &p.events[0];
    assert_eq!(e.target_confidence, Confidence::None);
    assert_eq!(
        serde_json::to_value(e).unwrap(),
        serde_json::json!({
            "id":e.id,"kind":"nxDesktopNotice","app":"Widget","title":"Widget","body":"有一条新通知",
            "ts":10,"expiresAt":300010,"windowId":null,"targetRef":null,"targetConfidence":"none"
        })
    );
    let first = h.query(&s, &Query::default(), 1100, 32000).unwrap();
    assert!(first.events.is_empty() && first.next == "1");
    h.configure(false, vec![], 1200);
    h.tick_with(3000, &[], |_, _| panic!());
    assert!(matches!(h.query(&s, &q, 3000, 32000), Err(Error::Denied)));
    h.configure(true, vec!["Widget".into()], 3100);
    assert!(h.query(&s, &q, 3100, 32000).unwrap().reset);
}
#[test]
fn first_subscription_skips_unread_backlog_only_for_that_device() {
    let mut h = hub();
    let a = scope("one");
    let b = scope("two");
    h.authorize(b.clone(), grant("Widget"), 0);
    let qa = start(&mut h, &a);
    let qb = cursor(&h.query(&b, &Query::default(), 500, 32000).unwrap());
    h.query(&a, &Query::default(), 500, 32000).unwrap();
    h.tick_with(1000, &[], |_, _| vec![row(1, 100), row(2, 600)]);
    assert_eq!(h.query(&a, &qa, 1000, 32000).unwrap().events.len(), 2);
    let page = h.query(&b, &qb, 1000, 32000).unwrap();
    assert_eq!(page.events.len(), 1);
    assert_eq!(page.events[0].ts, 600);
}

#[test]
fn sorted_batches_pages_and_budget_are_lossless() {
    let mut h = hub();
    let s = scope("one");
    let mut q = start(&mut h, &s);
    q.limit = Some(100);
    h.tick_with(1000, &[], |_, _| {
        (1..=65).rev().map(|i| row(i, 1)).collect()
    });
    assert_eq!(
        h.query(&s, &Query::default(), 1000, 32000).unwrap().next,
        "64"
    );
    h.tick_with(2000, &[], |after, _| {
        assert_eq!(after, (BASE + 10000, 64));
        vec![row(65, 1)]
    });
    assert!(matches!(h.query(&s, &q, 2000, 10), Err(Error::Budget)));
    let narrow = h.query(&s, &q, 2000, 450).unwrap();
    assert!(narrow.more && narrow.next == "1");
    for i in 0..5 {
        let p = h.query(&s, &q, 2000, 32000).unwrap();
        assert_eq!(p.events.len(), if i == 4 { 1 } else { 16 });
        assert_eq!(p.more, i != 4);
        assert_eq!(p.next, ((i + 1) * 16).min(65).to_string());
        q = cursor(&p);
    }
    q.after = Some("-1".into());
    assert!(matches!(
        h.query(&s, &q, 2000, 32000),
        Err(Error::InvalidCursor)
    ));
}
#[test]
fn independent_devices_and_domains_do_not_consume_each_other() {
    let mut h = hub();
    let a = scope("one");
    let b = scope("two");
    let other = Scope {
        account: "other".into(),
        ..a.clone()
    };
    h.authorize(b.clone(), grant("Widget"), 0);
    h.authorize(other.clone(), grant("Other"), 0);
    let qa = start(&mut h, &a);
    let qb = start(&mut h, &b);
    let qc = start(&mut h, &other);
    h.tick_with(1000, &[visible(1)], |_, _| vec![row(1, 1)]);
    let pa = h.query(&a, &qa, 1000, 32000).unwrap();
    assert!(h
        .query(&a, &cursor(&pa), 1000, 32000)
        .unwrap()
        .events
        .is_empty());
    let pb = h.query(&b, &qb, 1000, 32000).unwrap();
    assert_eq!(pa.events[0].id, pb.events[0].id);
    assert_ne!(pa.events[0].target_ref, pb.events[0].target_ref);
    assert!(h.query(&other, &qc, 1000, 32000).unwrap().events.is_empty());
    assert!(h.query(&b, &qa, 1000, 32000).unwrap().reset);
    let r = pa.events[0].target_ref.as_deref().unwrap();
    assert_eq!(
        h.resolve_target(&b, r, 1000, false, &[visible(1)]),
        Err(Error::Stale)
    );
    h.authorize(
        a.clone(),
        Grant {
            generation: 2,
            ..grant("Widget")
        },
        1001,
    );
    assert!(h.query(&a, &qa, 1001, 32000).unwrap().reset);
    h.revoke(&a);
    assert_eq!(
        h.resolve_target(&a, r, 1001, false, &[visible(1)]),
        Err(Error::Denied)
    );
    assert!(h.query(&b, &qb, 1001, 32000).unwrap().reset);
}
#[test]
fn remote_notices_ambiguous_or_hidden_origin_has_no_target() {
    let mut h = hub();
    let s = scope("one");
    let q = start(&mut h, &s);
    h.tick_with(1000, &[visible(11), visible(12)], |_, _| {
        vec![
            row(1, 1),
            Metadata {
                origin: Some(visible(13).window),
                ..row(2, 1)
            },
        ]
    });
    let page = h.query(&s, &q, 1000, 32000).unwrap();
    assert_eq!(page.events.len(), 2);
    for event in page.events {
        assert_eq!(event.target_confidence, Confidence::None);
        assert!(event.window_id.is_none() && event.target_ref.is_none());
    }
}

#[test]
fn window_resolution_checks_origin_visibility_reuse_lock_and_ttl() {
    let mut h = hub();
    let s = scope("one");
    let q = start(&mut h, &s);
    let w = visible(11).window;
    h.tick_with(1000, &[visible(11)], |_, _| {
        vec![
            row(1, 1),
            Metadata {
                origin: Some(w),
                ..row(2, 1)
            },
        ]
    });
    let p = h.query(&s, &q, 1000, 32000).unwrap();
    assert_eq!(p.events[0].target_confidence, Confidence::App);
    assert_eq!(p.events[1].target_confidence, Confidence::Exact);
    for e in p.events {
        assert_eq!(e.window_id.as_deref(), Some("c-3-b"));
        let r = e.target_ref.unwrap();
        let resolved = h
            .resolve_target(&s, &r, 1000, false, &[visible(11)])
            .unwrap();
        assert_eq!(
            serde_json::to_value(resolved).unwrap(),
            serde_json::json!({
                "windowId":"c-3-b","targetConfidence":e.target_confidence,"targetRef":r,"locked":false
            })
        );
        assert_eq!(
            h.resolve_target(&s, &r, 1000, true, &[visible(11)]),
            Err(Error::Locked)
        );
        assert_eq!(
            h.resolve_target(&s, &r, 1000, false, &[]),
            Err(Error::Stale)
        );
        assert_eq!(
            h.resolve_target(&s, &r, 1000, false, &[visible(12)]),
            Err(Error::Stale)
        );
    }
    let p = h.query(&s, &q, 1000, 32000).unwrap();
    let r = p.events[1].target_ref.as_ref().unwrap();
    assert_eq!(
        h.resolve_target(&s, r, 300001, false, &[visible(11)]),
        Err(Error::Stale)
    );
    let expired = h.query(&s, &q, 300001, 32000).unwrap();
    assert!(expired.reset && expired.events.is_empty());
}
#[test]
fn history_overflow_and_restart_reset_without_replay() {
    let mut h = hub();
    let s = scope("one");
    let mut q = start(&mut h, &s);
    for i in 0..5 {
        h.tick_with(1000 + i * 1000, &[], |_, _| {
            (1..=64).map(|id| row(i * 64 + id, 1)).collect()
        });
    }
    let p = h.query(&s, &q, 5000, 32000).unwrap();
    assert!(p.reset && p.events.is_empty() && p.next == "320");
    q.after = Some("64".into());
    assert!(h.query(&s, &q, 5000, 32000).unwrap().reset);
    assert!(hub().query(&s, &q, 5000, 32000).unwrap().reset);
}

#[test]
fn decimal_query_repairing_and_allowlist_rotation() {
    let q: Query = serde_json::from_value(serde_json::json!({"limit":"16"})).unwrap();
    assert_eq!(q.limit, Some(16));
    assert!(serde_json::from_value::<Query>(serde_json::json!({"after":1})).is_err());
    let mut h = hub();
    let s = scope("one");
    let q = start(&mut h, &s);
    h.configure(true, vec!["Other".into()], 10);
    h.tick_with(1000, &[], |_, _| panic!());
    assert!(h.query(&s, &q, 1000, 32000).unwrap().reset);
    let replacement = Scope {
        pairing: 2,
        ..s.clone()
    };
    h.authorize(replacement.clone(), grant("Other"), 1000);
    assert!(matches!(h.query(&s, &q, 1000, 32000), Err(Error::Denied)));
    assert!(h.query(&replacement, &q, 1000, 32000).unwrap().reset);
}

#[test]
fn audit_subscription_and_reset_block_zero_and_old_target() {
    let mut h = hub();
    let a = scope("one");
    h.tick_with(1000, &[], |_, _| vec![row(1, 500)]);
    let mut q = cursor(&h.query(&a, &Query::default(), 1000, 32000).unwrap());
    assert_eq!(q.after.as_deref(), Some("1"));
    q.after = Some("0".into());
    let p = h.query(&a, &q, 1000, 32000).unwrap();
    assert!(p.reset && p.events.is_empty());
    h.tick_with(2000, &[visible(1)], |_, _| vec![row(2, 1500)]);
    let fresh = h.query(&a, &cursor(&p), 2000, 32000).unwrap();
    let target = fresh.events[0].target_ref.as_ref().unwrap();
    let bad = Query {
        epoch: Some("0".into()),
        ..cursor(&fresh)
    };
    let reset = h.query(&a, &bad, 2000, 32000).unwrap();
    assert!(reset.reset);
    assert_eq!(
        h.resolve_target(&a, target, 2000, false, &[visible(1)]),
        Err(Error::Stale)
    );
    let zero = Query {
        after: Some("0".into()),
        ..cursor(&reset)
    };
    assert!(h.query(&a, &zero, 2000, 32000).unwrap().events.is_empty());
    h.tick_with(3000, &[], |_, _| vec![row(3, 1800), row(4, 2500)]);
    let page = h.query(&a, &cursor(&reset), 3000, 32000).unwrap();
    assert_eq!(page.events.len(), 1);
    assert_eq!(page.events[0].ts, 2500);
}

#[test]
fn audit_feed_limit_evicts_least_recently_used_scope() {
    let mut h = hub();
    for i in 1..MAX_FEEDS {
        h.authorize(scope(&i.to_string()), grant("Widget"), i as i64);
    }
    h.query(&scope("one"), &Query::default(), 100, 32000)
        .unwrap();
    h.authorize(
        Scope {
            account: "second".into(),
            ..scope("one")
        },
        grant("Widget"),
        101,
    );
    assert!(matches!(
        h.query(&scope("1"), &Query::default(), 102, 32000),
        Err(Error::Denied)
    ));
    h.query(&scope("one"), &Query::default(), 102, 32000)
        .unwrap();
}

#[test]
fn audit_watching_is_scoped_and_keys_are_opaque() {
    let mut h = hub();
    let a = scope("one");
    let b = scope("two");
    h.authorize(b.clone(), grant("Widget"), 0);
    let qa = start(&mut h, &a);
    let qb = start(&mut h, &b);
    h.tick_watching(
        1000,
        &[visible(1)],
        |s| Some(visible(if s == &a { 1 } else { 2 }).window),
        |_, _| vec![row(987654321, 1), row(987654322, 2)],
    );
    assert!(h.query(&a, &qa, 1000, 32000).unwrap().events.is_empty());
    let page = h.query(&b, &qb, 1000, 32000).unwrap();
    assert_eq!(page.events.len(), 2);
    assert_ne!(page.events[0].id, page.events[1].id);
    for e in &page.events {
        assert_eq!(e.id.len(), 32);
        assert!(e.id.bytes().all(|b| b.is_ascii_hexdigit()));
    }
    assert_eq!(
        h.query(&b, &qb, 1000, 32000).unwrap().events[0].id,
        page.events[0].id
    );
}
