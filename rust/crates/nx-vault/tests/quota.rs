use nx_vault::json::Json;
use nx_vault::quota::{
    automatic_targets, balance_target, next_relay_reset_at, normalize_quota, relay_candidate,
    relay_candidates, sanitize_cached_account, AccountQuota, ExhaustionKey, ExhaustionRound,
    ModelRelay, ModelSwitchEvent, QuotaWindow, RelayCooldown,
};

fn window(label: &str, duration: Option<f64>, used: f64, resets_at: f64) -> Json {
    let mut value = Json::object([
        ("label", Json::from(label)),
        ("used", Json::Float(used)),
        ("resets_at", Json::Float(resets_at)),
    ]);
    if let Some(duration) = duration {
        value.set("duration_mins", Json::Float(duration));
    }
    value
}

fn account(
    email: &str,
    plan: &str,
    five_used: f64,
    weekly_used: f64,
    resets_at: f64,
    fetched_at: f64,
) -> AccountQuota {
    let value = Json::object([
        ("email", Json::from(email)),
        ("plan", Json::from(plan)),
        ("ok", Json::Bool(true)),
        ("fetched_at", Json::Float(fetched_at)),
        (
            "windows",
            Json::Array(vec![
                window("5h", None, five_used, resets_at),
                window("周", None, weekly_used, resets_at + 100_000.0),
            ]),
        ),
    ]);
    AccountQuota::from_json(&value).unwrap()
}

#[test]
fn normalize_windows_and_exhausted_detection() {
    let now = 1_000.0;
    let healthy = account("plus@example.com", "plus", 40.0, 10.0, 2_000.0, 990.0);
    assert!(healthy.windows_complete);
    assert_eq!(healthy.relay_plan(), "plus");
    assert!(healthy.known_windows());
    assert!(healthy.fresh_windows(now, true));
    assert!(healthy.usable_windows(now, true));
    assert!(healthy.paid_target(now));
    assert!(healthy.exhausted_windows().is_empty());
    let snapshot = normalize_quota(&healthy);
    assert_eq!(snapshot.five_hour.as_ref().unwrap().used_pct, 40.0);
    assert_eq!(snapshot.five_hour.as_ref().unwrap().remaining_pct, 60.0);
    assert_eq!(snapshot.weekly.as_ref().unwrap().used_pct, 10.0);
    assert!(!snapshot.exhausted);

    let exhausted = account("plus@example.com", "plus", 100.0, 10.0, 2_000.0, 990.0);
    assert_eq!(exhausted.exhausted_windows().len(), 1);
    assert_eq!(exhausted.relay_exhaustion().len(), 1);
    assert!(!exhausted.paid_target(now));
    assert!(normalize_quota(&exhausted).exhausted);

    // A backend allowance or usable credits outranks the percentage.
    let mut allowed = exhausted.clone();
    allowed.allowed = Some(true);
    assert!(allowed.exhausted_windows().is_empty());
    let mut credited = exhausted.clone();
    credited.allowed = Some(false);
    credited.credits_declared = Some(true);
    credited.credit_status = Some("active".to_owned());
    credited.credit_balance = Some(5.0);
    assert!(credited.credits_available());
    assert!(credited.exhausted_windows().is_empty());
    assert!(credited.refused());

    // Pro only relays on the two tracked windows; other plans on any window.
    let mut pro = account("pro@example.com", "prolite", 10.0, 10.0, 2_000.0, 990.0);
    pro.windows.push(QuotaWindow {
        label: Some("other".to_owned()),
        duration_mins: Some(60.0),
        used: 100.0,
        resets_at: 2_000.0,
    });
    assert_eq!(pro.relay_plan(), "pro");
    assert_eq!(pro.windows.len(), 3);
    // The extra window makes the parsed list invalid as a complete cache only
    // when incomplete fields are missing; here all entries are complete.
    assert!(pro.windows_complete);
    let mut extra_exhausted = pro.clone();
    extra_exhausted.windows[2].used = 100.0;
    extra_exhausted.windows[0].used = 10.0;
    extra_exhausted.windows[1].used = 10.0;
    assert_eq!(extra_exhausted.exhausted_windows().len(), 1);
    assert!(extra_exhausted.relay_exhaustion().is_empty());
}

#[test]
fn malformed_cache_is_degraded_not_trusted() {
    let bad = Json::parse(
        r#"{"email":"a@example.com","plan":5,"ok":true,"fetched_at":"bad",
            "allowed":"yes","limit_reached":1,"credits_declared":"no",
            "reject_reason":"012345678901234567890123456789012345678901234567890123456789012345",
            "windows":[{"label":"5h","used":101,"resets_at":2000}]}"#,
    )
    .unwrap();
    let parsed = AccountQuota::from_json(&bad).unwrap();
    assert!(!parsed.windows_complete);
    assert!(!parsed.known_windows());
    let sanitized = sanitize_cached_account(&bad);
    assert_eq!(sanitized.bool_at("ok"), Some(false));
    assert!(sanitized
        .get("windows")
        .unwrap()
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(sanitized.str_at("error_code"), Some("cache_invalid"));
    assert_eq!(sanitized.str_at("plan"), Some("unknown"));
    assert!(sanitized.get("fetched_at").unwrap().is_null());
    assert!(sanitized.get("allowed").unwrap().is_null());
    assert!(sanitized.get("reject_reason").unwrap().is_null());

    let good = Json::parse(
        r#"{"email":"a@example.com","plan":"plus","ok":true,"fetched_at":990,
            "windows":[{"label":"5h","used":10,"resets_at":2000}]}"#,
    )
    .unwrap();
    let sanitized = sanitize_cached_account(&good);
    assert_eq!(sanitized.bool_at("ok"), Some(true));
    assert_eq!(
        sanitized.get("windows").unwrap().as_array().unwrap().len(),
        1
    );
}

#[test]
fn relay_ranking_requires_windows_and_prefers_healthy_capacity() {
    let now = 1_000.0;
    let mut accounts = vec![
        account("current@example.com", "plus", 100.0, 100.0, 500.0, 990.0),
        account("healthy@example.com", "plus", 20.0, 20.0, 2_000.0, 990.0),
        account("tight@example.com", "plus", 90.0, 50.0, 2_000.0, 990.0),
        account("emergency@example.com", "plus", 98.0, 99.0, 2_000.0, 990.0),
    ];
    // Plus requires both windows, even with a healthy weekly window.
    let weekly_only = Json::object([
        ("email", Json::from("weekly@example.com")),
        ("plan", Json::from("plus")),
        ("ok", Json::Bool(true)),
        ("fetched_at", Json::Float(990.0)),
        (
            "windows",
            Json::Array(vec![window("周", None, 30.0, 100_000.0)]),
        ),
    ]);
    accounts.push(AccountQuota::from_json(&weekly_only).unwrap());
    let order: Vec<String> =
        relay_candidates(&accounts, Some("current@example.com"), &[], now, None)
            .into_iter()
            .map(|index| accounts[index].email.clone())
            .collect();
    assert_eq!(
        order,
        vec![
            "healthy@example.com",
            "tight@example.com",
            "emergency@example.com"
        ]
    );
    let excluded = vec!["healthy@example.com".to_owned()];
    assert_eq!(
        relay_candidate(
            &accounts,
            Some("current@example.com"),
            Some("emergency@example.com"),
            &excluded,
            now,
            None
        )
        .map(|index| accounts[index].email.clone())
        .as_deref(),
        Some("emergency@example.com")
    );
    assert_eq!(
        relay_candidate(
            &accounts,
            Some("current@example.com"),
            Some("excluded-not-present@example.com"),
            &excluded,
            now,
            None
        )
        .map(|index| accounts[index].email.clone())
        .as_deref(),
        Some("tight@example.com")
    );

    // A Free source only explodes into paid targets; stale cache is ignored.
    let mut free_origin = accounts.clone();
    free_origin[0].plan = "free".to_owned();
    let targets = automatic_targets(
        &free_origin,
        Some("current@example.com"),
        &[],
        None,
        None,
        now,
        None,
    );
    assert_eq!(targets, vec!["healthy@example.com", "tight@example.com"]);
    let mut stale = accounts.clone();
    stale[1].fetched_at = Some(1.0);
    assert!(
        relay_candidates(&stale, Some("current@example.com"), &[], now, None)
            .iter()
            .all(|&index| accounts[index].email != "healthy@example.com")
    );
}

#[test]
fn weekly_pro_lite_uses_actual_remaining_and_health() {
    let now = 1_000.0;
    let mut lite = account("lite", "prolite", 0.0, 0.0, 2_000.0, 990.0);
    lite.windows.remove(0);
    let origin = account("current", "pro", 100.0, 100.0, 2_000.0, 990.0);
    let full_pro = account("pro", "pro", 0.0, 0.0, 2_000.0, 990.0);
    let plus_76 = account("plus_76", "plus", 24.0, 19.0, 2_000.0, 990.0);
    let plus_84 = account("plus_84", "plus", 0.0, 16.0, 2_000.0, 990.0);
    let healthy_plus = account("plus_80", "plus", 20.0, 20.0, 2_000.0, 990.0);
    let targets = |accounts: &[AccountQuota], pick| {
        automatic_targets(accounts, Some("current"), &[], pick, None, now, None)
    };
    for plus in [plus_76, plus_84] {
        assert_eq!(
            targets(&[origin.clone(), plus, lite.clone()], Some("current"))[0],
            "lite"
        );
    }
    assert_eq!(
        targets(&[origin.clone(), lite.clone(), full_pro], None)[0],
        "pro"
    );
    lite.windows[0].used = 90.0;
    let tight_pro = account("tight_pro", "pro", 90.0, 0.0, 2_000.0, 990.0);
    assert_eq!(
        targets(&[origin, lite, tight_pro, healthy_plus], None)[0],
        "plus_80"
    );
}

#[test]
fn pool_tracks_bottleneck_in_both_directions() {
    let mut lite = account("lite", "prolite", 0., 29., 2000., 990.);
    lite.windows.remove(0);
    let mut pool = vec![lite.clone()];
    for i in 0..7 {
        pool.push(account(&format!("plus{i}"), "plus", 0., 0., 2000., 990.));
    }
    let choose = |pool: &[AccountQuota], pick| relay_candidate(pool, None, pick, &[], 1000., None);
    assert_eq!(choose(&pool, None), Some(1));
    assert_eq!(choose(&pool, Some("lite")), Some(0));
    assert!(balance_target(
        default_policy(),
        &lite,
        &pool[1],
        1000.,
        None
    ));
    for plus in &mut pool[1..] {
        plus.windows[1].used = 50.;
    }
    assert_eq!(choose(&pool, None), Some(0));
    assert!(!balance_target(
        default_policy(),
        &pool[1],
        &lite,
        1000.,
        None
    ));
    pool[0].paused = true;
    assert_eq!(choose(&pool, Some("lite")), Some(1));
    let pro = account("pro", "pro", 35., 0., 2000., 990.);
    let plus = account("plus", "plus", 0., 0., 2000., 990.);
    assert!(balance_target(default_policy(), &pro, &plus, 1000., None));
    assert_eq!(choose(&[pro, plus.clone()], None), Some(1));
    for plan in ["team", "free"] {
        let other = account("other", plan, 0., 0., 2000., 990.);
        assert_eq!(choose(&[other, lite.clone()], Some("other")), Some(1));
    }
    for (used, health) in [
        (80., "healthy"),
        (80.01, "tight"),
        (95., "tight"),
        (95.01, "critical"),
    ] {
        lite.windows[0].used = used;
        assert_eq!(
            nx_vault::quota::relay_rank_summary(&lite).str_at("health"),
            Some(health)
        );
    }
    lite.windows[0].used = 0.;
    lite.windows[0].resets_at = plus.windows[0].resets_at.min(plus.windows[1].resets_at);
    assert_eq!(choose(&[lite.clone(), plus.clone()], None), Some(1));
    lite.windows[0].resets_at -= 1.;
    assert_eq!(choose(&[lite, plus], None), Some(0));
}

#[test]
fn underscored_lite_preserves_weekly_rank_and_eligibility() {
    let mut lite = account("lite", "prolite", 0., 28., 2000., 990.);
    lite.windows.remove(0);
    let mut alias = lite.clone();
    alias.plan = "pro_lite".into();
    assert_eq!(alias.relay_plan(), lite.relay_plan());
    assert_eq!(
        nx_vault::quota::relay_rank_summary(&alias),
        nx_vault::quota::relay_rank_summary(&lite)
    );
    assert_eq!(
        relay_candidate(&[alias], None, None, &[], 1000., None),
        Some(0)
    );
}

#[test]
fn weekly_lite_balances_to_the_highest_paid_bottleneck() {
    for plan in ["prolite", "pro_lite", " Pro_LiTe "] {
        let mut lite = account("lite", plan, 0., 28., 2000., 990.);
        lite.windows.remove(0);
        assert_eq!(lite.relay_plan(), "pro");
        assert!(lite.paid_target(1000.));
        let pool = [
            lite,
            account("free", "free", 0., 0., 2000., 990.),
            account("pro", "pro", 4., 0., 2000., 990.),
            account("plus", "plus", 0., 3., 2000., 990.),
        ];
        assert!(!balance_target(
            default_policy(),
            &pool[0],
            &pool[1],
            1000.,
            None
        ));
        assert_eq!(
            automatic_targets(
                &pool,
                Some("lite"),
                &[],
                None,
                Some(default_policy()),
                1000.,
                None
            ),
            ["plus", "pro"]
        );
    }
}

#[test]
fn plus_balance_boundaries_and_reverse_direction() {
    for (from, to, expected) in [
        (99., 20., true),
        (80., 96., true),
        (3., 19., true),
        (4., 20., true),
    ] {
        let mut lite = account("lite", "prolite", 0., 100. - from, 2000., 990.);
        lite.windows.remove(0);
        let plus = account("plus", "plus", 0., 100. - to, 2000., 990.);
        assert_eq!(
            balance_target(default_policy(), &lite, &plus, 1000., None),
            expected
        );
    }
    let plus = account("plus", "plus", 0., 28., 2000., 990.);
    for plan in ["pro", "prolite", "pro_lite"] {
        let mut pro = account("pro", plan, 0., 3., 2000., 990.);
        pro.windows.remove(0);
        assert!(pro.paid_target(1000.));
        assert!(!balance_target(default_policy(), &plus, &pro, 1000., None));
    }
}

#[test]
fn weekly_pro_balance_uses_five_points_even_at_low_quota() {
    let weekly = |name, plan, remaining| {
        let mut q = account(name, plan, 0., 100. - remaining, 2000., 990.);
        q.windows.remove(0);
        q
    };
    for (from, to) in [("pro", "prolite"), ("prolite", "pro")] {
        for (current, next, expected) in [
            (66., 100., true),
            (66., 82., true),
            (66., 70., false),
            (3., 19., true),
            (4., 20., true),
        ] {
            let pool = [weekly("active", from, current), weekly("next", to, next)];
            let targets = automatic_targets(
                &pool,
                Some("active"),
                &[],
                None,
                Some(default_policy()),
                1000.,
                None,
            );
            assert_eq!(!targets.is_empty(), expected, "{from} {current} -> {next}");
            assert!(!balance_target(
                default_policy(),
                &pool[1],
                &pool[0],
                1000.,
                None
            ));
        }
    }
}

#[test]
fn automatic_targets_respect_valid_pick_and_balance() {
    let now = 1_000.0;
    let accounts = vec![
        account("origin@example.com", "pro", 100.0, 100.0, 500.0, 990.0),
        account("pro@example.com", "pro", 20.0, 20.0, 2_000.0, 990.0),
        account("plus@example.com", "plus", 10.0, 10.0, 2_000.0, 990.0),
    ];
    // A verified manual pick takes priority over automatic percentage ranking.
    let targets = automatic_targets(
        &accounts,
        Some("origin@example.com"),
        &[],
        Some("plus@example.com"),
        None,
        now,
        None,
    );
    assert_eq!(targets, vec!["plus@example.com"]);
    // Picking the Pro address keeps the explicit choice.
    let targets = automatic_targets(
        &accounts,
        Some("origin@example.com"),
        &[],
        Some("pro@example.com"),
        None,
        now,
        None,
    );
    assert_eq!(targets, vec!["pro@example.com"]);
    // An excluded picked account falls back to an eligible target.
    let targets = automatic_targets(
        &accounts,
        Some("origin@example.com"),
        &["pro@example.com".to_owned()],
        Some("pro@example.com"),
        None,
        now,
        None,
    );
    assert_eq!(targets, vec!["plus@example.com"]);

    let origin = account(
        "old@example.com",
        "pro",
        30.0,
        60.0,
        1_000.0 + 190_000.0,
        990.0,
    );
    let target = account(
        "new@example.com",
        "pro",
        20.0,
        40.0,
        1_000.0 + 200_000.0,
        990.0,
    );
    assert!(origin.paid_target(now));
    assert!(target.paid_target(now));
    assert!(balance_target(
        default_policy(),
        &origin,
        &target,
        now,
        None
    ));
    let mut busy_target = target.clone();
    busy_target.windows[0].used = 81.0;
    assert!(!balance_target(
        default_policy(),
        &origin,
        &busy_target,
        now,
        None
    ));
    let mut different_plan = target.clone();
    different_plan.plan = "plus".to_owned();
    assert!(balance_target(
        default_policy(),
        &origin,
        &different_plan,
        now,
        None
    ));
    assert!(!balance_target(
        default_policy(),
        &origin,
        &target,
        now,
        Some(false)
    ));
}

#[test]
fn model_relay_refusals_caps_and_state_roundtrip() {
    let now = 1_000_000.0;
    let mut relay = ModelRelay::new();
    let account = account("pro@example.com", "pro", 10.0, 10.0, now + 10_000.0, now);
    assert!(relay.available(&account, None, now));
    relay.reject(&account, "gpt-5", Some("turn-1"), now);
    assert!(!relay.available(&account, None, now));
    assert!(!relay.available(&account, Some(&["gpt-5".to_owned()]), now));
    assert!(relay.available(&account, Some(&["gpt-6".to_owned()]), now));
    // Duplicate turn rejection does not extend the refusal window.
    let saved = relay.clone();
    relay.reject(&account, "gpt-5", Some("turn-1"), now + 10.0);
    assert_eq!(relay.refused_until, saved.refused_until);
    // Expired refusals are pruned on sync.
    assert!(relay.available(&account, None, now + 86_401.0));
    let state = saved.to_state();
    let restored = ModelRelay::from_state(&state, now);
    assert_eq!(restored.refused_until, saved.refused_until);
    assert!(ModelRelay::from_state(&state, now + 90_000.0)
        .refused_until
        .is_empty());

    let event = ModelSwitchEvent {
        thread_id: "thread-a".to_owned(),
        failure_kind: "model_not_supported".to_owned(),
    };
    relay.switched(std::slice::from_ref(&event), Some(now), now);
    relay.switched(std::slice::from_ref(&event), Some(now + 1.0), now + 1.0);
    assert!(relay.capped("thread-a", now + 2.0));
    assert!(!relay.global_capped(now + 2.0));
    relay.switched(&[event], Some(now + 2.0), now + 2.0);
    assert!(relay.global_capped(now + 3.0));
    assert!(!relay.global_capped(now + 3_700.0));
}

#[test]
fn cooldown_and_exhaustion_round_stop_thrashing() {
    let mut cooldown = RelayCooldown::new();
    assert!(cooldown.allow_auto(0.0));
    cooldown.arm_auto_retry(100.0, 60.0);
    assert!(!cooldown.allow_auto(159.0));
    assert!(cooldown.allow_auto(160.0));
    cooldown.arm_balance(100.0, 600.0);
    assert!(!cooldown.allow_balance(699.0));
    assert!(cooldown.allow_balance(700.0));
    cooldown.arm_recovery_attempt(100.0);
    assert!(!cooldown.allow_recovery(159.0));
    assert!(cooldown.allow_recovery(160.0));
    cooldown.arm_refresh(100.0);
    assert!(!cooldown.allow_refresh(159.9));
    assert!(cooldown.allow_refresh(160.0));

    let windows = vec![QuotaWindow {
        label: Some("5h".to_owned()),
        duration_mins: None,
        used: 100.0,
        resets_at: 2_000.0,
    }];
    let key = ExhaustionKey::new("a@example.com", &windows);
    let mut round = ExhaustionRound::new();
    assert!(round.accept(key.clone()));
    assert!(!round.accept(key));
    let other = ExhaustionKey::new(
        "a@example.com",
        &[QuotaWindow {
            label: Some("5h".to_owned()),
            duration_mins: None,
            used: 100.0,
            resets_at: 3_000.0,
        }],
    );
    assert!(round.accept(other));
}

#[test]
fn next_relay_reset_uses_earliest_fully_reset_account() {
    let now = 1_000.0;
    let first = AccountQuota::from_json(&Json::object([
        ("email", Json::from("a@example.com")),
        ("plan", Json::from("plus")),
        ("ok", Json::Bool(true)),
        ("fetched_at", Json::Float(990.0)),
        (
            "windows",
            Json::Array(vec![
                window("5h", None, 100.0, 1_500.0),
                window("周", None, 10.0, 2_000.0),
            ]),
        ),
    ]))
    .unwrap();
    let second = AccountQuota::from_json(&Json::object([
        ("email", Json::from("b@example.com")),
        ("plan", Json::from("plus")),
        ("ok", Json::Bool(true)),
        ("fetched_at", Json::Float(990.0)),
        (
            "windows",
            Json::Array(vec![
                window("5h", None, 100.0, 1_200.0),
                window("周", None, 100.0, 1_300.0),
            ]),
        ),
    ]))
    .unwrap();
    let excluded = vec!["b@example.com".to_owned()];
    assert_eq!(
        next_relay_reset_at(&[first.clone(), second.clone()], &[], now),
        Some(1_300.0)
    );
    assert_eq!(
        next_relay_reset_at(&[first, second], &excluded, now),
        Some(1_500.0)
    );
}

#[test]
fn only_pro_balances_and_plus_waits_for_exhaustion() {
    let next = account("next", "plus", 0., 0., 2000., 990.);
    for remaining in [84., 81., 61., 51., 1.] {
        let source = account("source", "plus", 100. - remaining, 0., 2000., 990.);
        assert!(!balance_target(
            default_policy(),
            &source,
            &next,
            1000.,
            None
        ));
        assert!(source.relay_exhaustion().is_empty());
    }
    for (five, week) in [(100., 0.), (0., 100.)] {
        let source = account("source", "plus", five, week, 2000., 990.);
        assert_eq!(source.relay_exhaustion().len(), 1);
    }
    for plan in ["pro", "prolite"] {
        for gap in [4., 5., 6.] {
            let source = account("source", plan, gap, 0., 2000., 990.);
            assert_eq!(
                balance_target(default_policy(), &source, &next, 1000., None),
                true
            );
            for target in ["pro", "prolite"] {
                let other = account("other", target, 0., 0., 2000., 990.);
                assert_eq!(
                    balance_target(default_policy(), &source, &other, 1000., None),
                    gap >= 5.
                );
            }
        }
    }
}

fn default_policy() -> nx_vault::settings::RelayPolicy {
    nx_vault::settings::RelayPolicy::enabled(&nx_vault::json::Json::object([(
        "auto_relay",
        true.into(),
    )]))
    .unwrap()
}

#[test]
fn plus_preference_waits_for_exhaustion_then_returns_on_recovery() {
    let lite = account("lite", "pro_lite", 0., 10., 2000., 990.);
    let mut limited = account("limited", "plus", 0., 0., 2000., 990.);
    limited.limit_reached = Some(true);
    let mut pool = [
        lite,
        limited,
        account("plus", "plus", 0., 100., 2000., 990.),
    ];
    let choose = |pool: &[AccountQuota], current, policy| {
        automatic_targets(pool, Some(current), &[], None, policy, 1000., None)
    };
    let policy = Some(default_policy());
    assert_eq!(choose(&pool, "plus", None), ["lite"]);
    assert!(choose(&pool, "lite", policy).is_empty());
    for left in [0.01, 1., 5., 12., 19.] {
        pool[2].windows[1].used = 100. - left;
        assert_eq!(choose(&pool, "lite", policy), ["plus"]);
        assert!(choose(&pool, "plus", policy).is_empty());
    }
}

#[test]
fn proactive_policy_orders_plus_and_prevents_cycles() {
    let mut source = account("amazlulu", "pro_lite", 0., 23., 2000., 990.);
    source.windows.remove(0);
    let plus = |left| account("plus", "plus", 0., 100. - left, 2000., 990.);
    let pro = |left| account("pro", "pro", 0., 100. - left, 2000., 990.);
    let mut policy = default_policy();
    let pool = [
        source.clone(),
        pro(99.),
        plus(84.),
        account("other", "plus", 0., 25., 2000., 990.),
    ];
    let choose = |pick, excluded: &[String]| {
        automatic_targets(
            &pool,
            Some("amazlulu"),
            excluded,
            pick,
            Some(policy),
            1000.,
            None,
        )
    };
    assert_eq!(choose(None, &[]), ["plus", "other"]);
    assert_eq!(choose(Some("pro"), &[]), ["pro"]);
    assert_eq!(choose(None, &["plus".into()]), ["other", "pro"]);
    for left in [0., 19., 19.99] {
        assert_eq!(
            balance_target(policy, &source, &plus(left), 1000., None),
            left > 0.
        );
    }
    policy.balance_quota = false;
    assert!(balance_target(policy, &source, &plus(20.), 1000., None));
    assert!(!balance_target(policy, &source, &pro(99.), 1000., None));
    policy.balance_quota = true;
    policy.prefer_plus_over_pro = false;
    for (from, to, expected) in [
        (10., 18., true),
        (15., 12., false),
        (10., 11., true),
        (77., 84., true),
        (85., 88., false),
        (80., 81., true),
        (77., 77., false),
        (77., 76., false),
    ] {
        assert_eq!(
            balance_target(policy, &pro(from), &plus(to), 1000., None),
            expected
        );
    }
    for (a, b) in [(10., 14.), (14., 10.), (75., 77.), (77., 75.), (75., 75.)] {
        let mut lite = source.clone();
        lite.windows[0].used = 100. - a;
        assert!(!balance_target(policy, &lite, &pro(b), 1000., None));
    }
    policy.pro_reserve_percent = 0;
    assert!(balance_target(policy, &pro(10.), &plus(18.), 1000., None));
    assert!(!balance_target(policy, &pro(10.), &plus(14.), 1000., None));
    policy.balance_gap_percent = 8;
    assert!(!balance_target(policy, &source, &plus(84.), 1000., None));
    assert!(balance_target(policy, &source, &plus(85.), 1000., None));
}
