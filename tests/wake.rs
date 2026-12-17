use maa_harness::timeline::wake;
use serde_json::{Value, json};

fn input() -> Value {
    serde_json::from_slice(wake::DEMO).unwrap()
}
fn run(data: &Value) -> Value {
    serde_json::to_value(wake::recommend(&serde_json::to_vec(data).unwrap()).unwrap()).unwrap()
}

#[test]
fn e1_combines_nearby_signals_without_delaying_the_first() {
    let mut v = input();
    let r = run(&v);
    assert_eq!(r["at"], "2026-12-17T18:18:00+08:00");
    assert_eq!(r["mode"], "dynamic");
    assert_eq!(r["wait_minutes"], 368);
    assert_eq!(r["reasons"][0]["source"], "sanity");
    assert_eq!(r["reasons"][1]["source"], "base");
    v["sanity"]["next_in_minutes"] = json!(2);
    v["observed_at"] = json!("2026-12-17T04:05:00Z");
    assert_eq!(run(&v)["at"], "2026-12-17T18:09:00+08:00");
    v["base_due"] = json!("2026-12-17T05:30:00Z");
    let earlier = run(&v);
    assert_eq!(earlier["at"], "2026-12-17T13:20:00+08:00");
    assert_eq!(earlier["reasons"].as_array().unwrap().len(), 1);
    assert_eq!(earlier["reasons"][0]["source"], "base");
}

#[test]
fn e2_stale_and_missing_signals_keep_the_fixed_safety_net() {
    let mut v = input();
    v["observed_at"] = json!("2026-12-17T11:40:00+08:00");
    assert_eq!(run(&v)["mode"], "dynamic");
    v["observed_at"] = json!("2026-12-17T11:39:00+08:00");
    let stale = run(&v);
    assert_eq!(stale["mode"], "fallback");
    assert_eq!(stale["at"], "2026-12-17T14:00:00+08:00");
    assert_eq!(stale["ignored"].as_array().unwrap().len(), 2);
    v = input();
    v.as_object_mut().unwrap().remove("base_due");
    assert_eq!(run(&v)["mode"], "mixed");
    assert_eq!(run(&v)["at"], "2026-12-17T14:00:00+08:00");
    v["sanity"]["current"] = json!(120);
    assert_eq!(run(&v)["at"], "2026-12-17T13:30:00+08:00");
    v.as_object_mut().unwrap().remove("observed_at");
    assert_eq!(run(&v)["mode"], "fallback");
}

#[test]
fn e3_overnight_windows_and_next_day_fallback() {
    let mut v = input();
    v["policy"]["allowed"] = json!([{"start":"20:00","end":"06:00"}]);
    v["logins"] = json!(["05:00", "20:00", "06:00"]);
    v["now"] = json!("2026-12-31T22:00:00+08:00");
    assert_eq!(run(&v)["at"], "2027-01-01T05:00:00+08:00");
    v["observed_at"] = v["now"].clone();
    v["sanity"]["current"] = json!(5);
    v["base_due"] = json!("2027-01-01T06:10:00+08:00");
    let r = run(&v);
    assert_eq!(r["at"], "2027-01-01T05:59:00+08:00");
    assert_eq!(r["window_adjustment"], "earlier");
    assert_eq!(r["reasons"][0]["late_minutes"], 0);
    v = input();
    v["policy"]["allowed"] = json!([{"start":"20:00","end":"06:00"}]);
    let r = run(&v);
    assert_eq!(r["window_adjustment"], "later");
    assert_eq!(r["at"], "2026-12-17T20:00:00+08:00");
    assert_eq!(r["reasons"][0]["late_minutes"], 92);
}

#[test]
fn e4_distinguishes_lead_time_from_deadline_and_handles_already_full() {
    let mut v = input();
    v["base_due"] = json!("2026-12-17T13:15:00+08:00");
    let r = run(&v);
    assert_eq!(r["at"], "2026-12-17T13:10:00+08:00");
    assert_eq!(r["interval_limited"], true);
    assert_eq!(r["reasons"][0]["late_minutes"], 0);
    v["sanity"]["current"] = json!(140);
    let r = run(&v);
    assert_eq!(r["reasons"][0]["source"], "sanity");
    assert_eq!(r["reasons"][0]["late_minutes"], 60);
}

#[test]
fn e6_rejects_bad_inputs_and_impossible_fallbacks() {
    for (path, value) in [
        ("/policy/min_interval_minutes", json!(0)),
        ("/policy/lead_minutes", json!(1441)),
        ("/policy/allowed", json!([])),
        ("/policy/allowed", json!([{"start":"09:00","end":"09:00"}])),
        ("/policy/allowed", json!([{"start":"22:00","end":"23:00"}])),
        ("/observed_at", json!("2026-12-17T12:11:00+08:00")),
        ("/logins", json!(["08:00", "08:00"])),
    ] {
        let mut v = input();
        *v.pointer_mut(path).unwrap() = value;
        assert!(
            wake::recommend(&serde_json::to_vec(&v).unwrap()).is_err(),
            "{path}"
        );
    }
}
