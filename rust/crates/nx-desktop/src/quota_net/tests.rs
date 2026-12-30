use super::*;

#[test]
fn quota_jobs_panics_release_all_lanes_and_wake_joiners() {
    use crate::ports::SystemClock;
    let queue = SharedQueries::default();
    let key = |i: usize| FlightKey {
        credential: i.to_string(),
        path: PathBuf::new(),
    };
    std::thread::scope(|scope| {
        let mut leaders = Vec::new();
        let mut waiters = Vec::new();
        let queue = &queue;
        for i in 0..3 {
            let (tx, rx) = std::sync::mpsc::channel();
            let (started, ready) = std::sync::mpsc::channel();
            let leader = scope.spawn(move || {
                queue.query(key(i), i, &SystemClock, u64::MAX, None, || {
                    started.send(()).unwrap();
                    rx.recv_timeout(Duration::from_secs(10)).unwrap();
                    panic!("injected quota panic");
                })
            });
            ready.recv_timeout(Duration::from_secs(5)).unwrap();
            leaders.push((tx, leader));
            waiters.push(scope.spawn(move || {
                queue.query(
                    key(i),
                    i,
                    &SystemClock,
                    SystemClock.monotonic_ms() + 5000,
                    None,
                    || panic!("duplicate request"),
                )
            }));
        }
        let until = std::time::Instant::now() + Duration::from_secs(3);
        // Each answer is held by the schedule, leader guard and joined caller.
        while !queue.lock().lanes.iter().all(|lane| {
            lane.as_ref()
                .is_some_and(|(_, a)| Arc::strong_count(a) == 3)
        }) {
            assert!(std::time::Instant::now() < until);
            std::thread::yield_now();
        }
        for (tx, leader) in leaders {
            tx.send(()).unwrap();
            assert!(leader.join().is_err());
        }
        assert!(queue.lock().lanes.iter().all(Option::is_none));
        assert!(queue
            .query(
                key(3),
                0,
                &SystemClock,
                SystemClock.monotonic_ms() + 500,
                None,
                || Ok(Json::Null)
            )
            .is_ok());
        for waiter in waiters {
            assert!(
                matches!(waiter.join().unwrap(), Err(e) if e.code.as_str() == Some("query_aborted"))
            );
        }
    });
}

#[test]
fn quota_jobs_all_callers_share_three_lanes() {
    use crate::ports::SystemClock;
    let queue = SharedQueries::default();
    let key = |n: usize| FlightKey {
        credential: n.to_string(),
        path: PathBuf::new(),
    };
    let (started, rx) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let mut releases = Vec::new();
        for i in 0..3 {
            let (tx, release) = std::sync::mpsc::channel();
            releases.push(tx);
            let (queue, started) = (&queue, started.clone());
            scope.spawn(move || {
                let result = queue.query(key(i), i, &SystemClock, u64::MAX, None, || {
                    started.send(()).unwrap();
                    release.recv_timeout(Duration::from_secs(5)).unwrap();
                    Ok(Json::Null)
                });
                assert!(result.is_ok());
            });
        }
        for _ in 0..3 {
            rx.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        let deadline = SystemClock.monotonic_ms() + 20;
        let fourth = queue.query(key(3), 0, &SystemClock, deadline, None, || Ok(Json::Null));
        for tx in releases {
            tx.send(()).unwrap();
        }
        assert!(matches!(fourth,Err(e) if e.code.as_str()==Some("deferred")));
    });
}
