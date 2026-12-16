use maa_harness::timeline::simulate;
use serde_json::{Value, json};

fn scene() -> Value {
    json!({"start":"2026-12-16T00:00:00+08:00","days":1,
        "logins":["00:00","00:02","00:03","00:08","00:09"],
        "sanity":{"current":1,"max":5,"next_in_minutes":3}})
}

fn run(v: Value) -> Value {
    serde_json::to_value(simulate(&serde_json::to_vec(&v).unwrap(), None).unwrap()).unwrap()
}

#[test]
fn s1_preserves_partial_minutes_across_observations() {
    let mut v = scene();
    let many = run(v.clone());
    for (i, (current, until)) in [(1, 21), (1, 19), (2, 18), (2, 13), (3, 12)]
        .into_iter()
        .enumerate()
    {
        let s = &many["ticks"][i]["sanity"];
        assert_eq!(s["current"], current);
        assert_eq!(s["minutes_until_full"], until);
    }
    v["logins"] = json!(["00:09"]);
    let one = run(v);
    assert_eq!(many["ticks"][4]["sanity"], one["ticks"][0]["sanity"]);
    assert_eq!(many["sanity"], one["sanity"]);
}

#[test]
fn s2_pauses_at_cap_and_only_resumes_below_it() {
    let mut v = scene();
    v["sanity"] = json!({"current":7,"max":5});
    v["changes"] = json!([
        {"at":"2026-12-16T00:02:00+08:00","spent":2},
        {"at":"2026-12-16T00:03:00+08:00","spent":1}
    ]);
    let result = run(v);
    let ticks = &result["ticks"];
    assert_eq!(ticks[0]["sanity"]["current"], 7);
    assert_eq!(ticks[1]["sanity"]["current"], 5);
    assert_eq!(ticks[2]["sanity"]["minutes_until_full"], 6);
    assert_eq!(ticks[3]["sanity"]["current"], 4);
    assert_eq!(ticks[4]["sanity"]["current"], 5);
    assert_eq!(result["sanity"]["capped_minutes"], 1434);
    assert_eq!(result["sanity"]["recovered"], 1);
}

#[test]
fn s3_regenerates_before_spending_and_never_charges_a_recommendation() {
    let mut v = scene();
    v["changes"] = json!([{"at":"2026-12-16T00:03:00+08:00","spent":2}]);
    let result = run(v.clone());
    assert_eq!(result["ticks"][2]["sanity"]["current"], 0);
    assert_eq!(result["sanity"]["spent"], 2);
    v["changes"][0]["spent"] = json!(3);
    assert!(simulate(&serde_json::to_vec(&v).unwrap(), None).is_err());
    v.as_object_mut().unwrap().remove("sanity");
    assert!(simulate(&serde_json::to_vec(&v).unwrap(), None).is_err());
}

#[test]
fn s4_drops_immediately_affect_planning_and_invalid_updates_fail() {
    let mut v = scene();
    v["changes"] = json!([{"at":"2026-12-16T00:02:00+08:00","drops":{"先锋芯片组":4}}]);
    let result = run(v.clone());
    assert_eq!(result["ticks"][0]["decision"]["stage"], "PR-C-2");
    assert_eq!(result["ticks"][1]["decision"]["stage"], "PR-D-1");
    for invalid in [
        json!({"先锋芯片组":0}),
        json!({"先锋芯片组":u32::MAX}),
        json!({"无初始库存":2}),
    ] {
        let mut bad = v.clone();
        bad["changes"][0]["drops"] = invalid;
        assert!(simulate(&serde_json::to_vec(&bad).unwrap(), None).is_err());
    }
    v["changes"][0]["inventory"] = json!({"先锋芯片组":3});
    assert!(simulate(&serde_json::to_vec(&v).unwrap(), None).is_err());
}

#[test]
fn s5_settles_remaining_minutes_and_excludes_end_actions() {
    let mut v = scene();
    v["sanity"] = json!({"current":0,"max":300});
    v["changes"] = json!([{"at":"2026-12-17T00:00:00+08:00","spent":60}]);
    let result = run(v);
    assert_eq!(result["sanity"]["current"], 240);
    assert_eq!(result["sanity"]["spent"], 0);
    assert_eq!(result["sanity"]["minutes_until_full"], 360);
}

#[test]
fn s6_optional_meter_and_conservation() {
    let mut v = scene();
    v.as_object_mut().unwrap().remove("sanity");
    let disabled = run(v.clone());
    assert!(disabled.get("sanity").is_none());
    assert!(disabled["ticks"][0].get("sanity").is_none());
    for bad in [
        json!({"current":0,"max":0}),
        json!({"current":0,"max":2,"next_in_minutes":7}),
        json!({"current":2,"max":2,"next_in_minutes":1}),
    ] {
        v["sanity"] = bad;
        assert!(simulate(&serde_json::to_vec(&v).unwrap(), None).is_err());
    }
    let sample: Value = serde_json::from_slice(maa_harness::timeline::DEMO).unwrap();
    let initial = sample["sanity"]["current"].as_u64().unwrap();
    let out = run(sample);
    let s = &out["sanity"];
    assert_eq!(
        s["current"].as_u64().unwrap() + s["spent"].as_u64().unwrap(),
        initial + s["recovered"].as_u64().unwrap()
    );
}

#[test]
fn s6_builtin_totals_cover_the_full_week() {
    let report = simulate(maa_harness::timeline::DEMO, None).unwrap();
    let summary = report.sanity.unwrap();
    assert_eq!(
        (summary.current, summary.recovered, summary.spent),
        (135, 500, 450)
    );
    assert_eq!(summary.capped_minutes, 7 * 1440 - 500 * 6);
    let first_spend = report.ticks[2].sanity.as_ref().unwrap();
    assert_eq!((first_spend.current, first_spend.capped_minutes), (45, 300));
}
