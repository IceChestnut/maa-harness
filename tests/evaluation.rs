use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Output},
};

fn case() -> Value {
    json!({
        "name":"two-vs-six", "days":1,"start":"2026-12-17T00:00:00+08:00",
        "logins":["00:00","12:00"],"sanity":{"current":40,"max":40},
        "wake":{"min_interval_minutes":60,"merge_minutes":0,"lead_minutes":0,"max_age_minutes":0},
        "actions":{"cost":10,"yield_per_run":1,"max_runs":4,"base_cycle_minutes":360},
        "snapshot":{"period":"off","box":{"operators":[],"copilots":[]},"costs":{},
            "inventory":{"chip":0,"rock":0},"stock_targets":{"chip":12},
            "routes":[
                {"stage":"PR","kind":"chip","item":"chip","open":true,"auto_deploy":true},
                {"stage":"1-7","kind":"regular","item":"rock","open":true,"auto_deploy":true}
            ]}
    })
}

fn invoke(scenarios: Value) -> Output {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("suite.json");
    let bytes = json!({"scenarios":scenarios}).to_string();
    fs::write(&file, &bytes).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_maa-harness"))
        .current_dir(root.path())
        .args(["evaluate", "suite.json", "--json"])
        .output()
        .unwrap();
    assert_eq!(fs::read_to_string(file).unwrap(), bytes);
    assert_eq!(root.path().read_dir().unwrap().count(), 1);
    out
}

fn compare(case: Value) -> Value {
    let out = invoke(json!([case]));
    assert!(out.status.success(), "{out:?}");
    serde_json::from_slice::<Value>(&out.stdout).unwrap()["scenarios"][0].take()
}

#[test]
fn f1_same_start_but_dynamic_post_action_wakes_change_the_session_count() {
    let report = compare(case());
    let fixed = &report["fixed"]["visits"];
    let dynamic = &report["dynamic"]["visits"];
    assert_eq!(fixed.as_array().unwrap().len(), 2);
    assert_eq!(dynamic.as_array().unwrap().len(), 6);
    for key in ["at", "before", "after", "spent", "gained", "stage"] {
        assert_eq!(fixed[0][key], dynamic[0][key]);
    }
    assert_eq!(dynamic[0]["next_at"], "2026-12-17T04:00:00+08:00");
    assert_eq!(dynamic[1]["at"], dynamic[0]["next_at"]);
    assert_eq!(fixed[1]["at"], "2026-12-17T12:00:00+08:00");
}

#[test]
fn f2_costs_follow_completed_runs_and_sanity_is_conserved() {
    let r = compare(case());
    for side in ["fixed", "dynamic"] {
        let stats = &r[side]["metrics"];
        assert_eq!(
            40 + stats["recovered"].as_u64().unwrap(),
            stats["spent"].as_u64().unwrap() + stats["remaining"].as_u64().unwrap()
        );
        for v in r[side]["visits"].as_array().unwrap() {
            assert_eq!(v["spent"], v["runs"].as_u64().unwrap() * 10);
            assert_eq!(v["gained"], v["runs"]);
        }
    }
    let mut low = case();
    low["sanity"]["current"] = json!(9);
    let r = compare(low);
    let first = &r["fixed"]["visits"][0];
    assert_eq!(first["spent"], 0);
    assert_eq!(first["gained"], 0);
    assert_eq!(first["after"], 9);
}

#[test]
fn f3_no_lookahead_and_external_rewards_arrive_before_battle() {
    let original = compare(case());
    let mut changed = case();
    changed["changes"] = json!([{"at":"2026-12-17T04:00:00+08:00","grants":{"chip":8}}]);
    let r = compare(changed);
    assert_eq!(r["grants"]["chip"], 8);
    for side in ["fixed", "dynamic"] {
        assert_eq!(r[side]["loot"]["chip"], 4);
        assert_eq!(original[side]["visits"][0], r[side]["visits"][0]);
        assert_eq!(r[side]["visits"][1]["stage"], "1-7");
        assert_eq!(
            r[side]["targets"]["chip"]["met_at"],
            "2026-12-17T04:00:00+08:00"
        );
    }
}

#[test]
fn f3_no_route_cannot_spend_and_last_external_grant_counts_before_end() {
    let mut v = case();
    v["changes"] = json!([
        {"at":"2026-12-17T00:00:00+08:00","open":{"PR":false,"1-7":false}},
        {"at":"2026-12-17T23:59:00+08:00","grants":{"chip":12}},
        {"at":"2026-12-18T00:00:00+08:00","grants":{"chip":5}}
    ]);
    let out = compare(v);
    assert_eq!(out["grants"]["chip"], 12);
    for side in ["fixed", "dynamic"] {
        assert_eq!(out[side]["metrics"]["runs"], 0);
        assert_eq!(out[side]["metrics"]["spent"], 0);
        assert_eq!(out[side]["metrics"]["completed"], 1);
        assert_eq!(out[side]["metrics"]["capped_minutes"], 1440);
        assert_eq!(out[side]["targets"]["chip"]["ending"], 12);
        assert_eq!(out[side]["loot"], json!({}));
    }
}

#[test]
fn f5_disabled_base_and_yield_rounding_have_explicit_units() {
    let mut v = case();
    v["actions"]
        .as_object_mut()
        .unwrap()
        .remove("base_cycle_minutes");
    v["actions"]["yield_per_run"] = json!(5);
    let report = compare(v);
    for side in ["fixed", "dynamic"] {
        assert!(report[side]["metrics"]["base_overdue_minutes"].is_null());
        assert_eq!(report[side]["visits"][0]["runs"], 3);
        assert_eq!(report[side]["visits"][0]["gained"], 15);
        assert_eq!(report[side]["visits"][0]["spent"], 30);
        assert_eq!(report[side]["loot"]["chip"], 15);
    }
    assert!(report["delta"]["base_overdue_minutes"].is_null());
}

#[test]
fn f4_targets_depend_on_stock_not_recommendation_count() {
    let r = compare(case());
    assert_eq!(r["fixed"]["targets"]["chip"]["ending"], 8);
    assert_eq!(r["fixed"]["metrics"]["completed"], 0);
    assert_eq!(r["dynamic"]["targets"]["chip"]["ending"], 12);
    assert_eq!(
        r["dynamic"]["targets"]["chip"]["met_at"],
        "2026-12-17T08:00:00+08:00"
    );
    assert_eq!(r["dynamic"]["metrics"]["completed"], 1);
    let mut v = case();
    v["snapshot"]["inventory"]["chip"] = json!(12);
    let r = compare(v);
    assert_eq!(r["fixed"]["metrics"]["targets"], 0);
    assert!(r["fixed"]["metrics"]["completion_percent"].is_null());
}

#[test]
fn f5_counts_the_tail_and_reports_signed_deltas() {
    let r = compare(case());
    assert_eq!(r["fixed"]["metrics"]["capped_minutes"], 960);
    assert_eq!(r["dynamic"]["metrics"]["capped_minutes"], 0);
    assert_eq!(r["delta"]["capped_minutes"], -960);
    assert_eq!(r["delta"]["base_overdue_minutes"], -720);
    assert_eq!(r["delta"]["logins"], 4);
    assert_eq!(r["delta"]["completed"], 1);
}

#[test]
fn f6_scenario_order_does_not_affect_results() {
    let a = case();
    let mut b = case();
    b["name"] = json!("cheap");
    b["actions"]["cost"] = json!(3);
    let forward = invoke(json!([a, b]));
    let reverse = invoke(json!([b, a]));
    assert!(forward.status.success() && reverse.status.success());
    let read =
        |out: &Output| serde_json::from_slice::<Value>(&out.stdout).unwrap()["scenarios"].take();
    let f = read(&forward);
    let r = read(&reverse);
    assert_eq!(f[0], r[1]);
    assert_eq!(f[1], r[0]);
    assert_ne!(f[0]["fixed"]["metrics"], f[1]["fixed"]["metrics"]);
}

#[test]
fn f7_invalid_inputs_reject_the_whole_suite() {
    for (field, bad) in [
        ("/actions/cost", json!(0)),
        ("/actions/max_runs", json!(0)),
        ("/logins", json!(["06:00", "06:01"])),
        ("/snapshot/inventory", json!({})),
        ("/actions/yield_per_run", json!(u32::MAX)),
    ] {
        let mut bad_case = case();
        bad_case["name"] = json!("bad");
        *bad_case.pointer_mut(field).unwrap() = bad;
        let result = invoke(json!([case(), bad_case]));
        assert_eq!(result.status.code(), Some(1), "{field}");
        assert!(result.stdout.is_empty());
    }
    for key in ["spent", "drops", "inventory", "base_due"] {
        let mut c = case();
        c["changes"] = json!([{"at":"2026-12-17T08:00:00+08:00",(key):1}]);
        assert_eq!(invoke(json!([c])).status.code(), Some(1));
    }
    assert_eq!(invoke(json!([case(), case()])).status.code(), Some(1));
}

#[test]
fn f8_embedded_suite_is_offline_reproducible_and_readable() {
    let dir = tempfile::tempdir().unwrap();
    let eval = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_maa-harness"))
            .current_dir(dir.path())
            .arg("evaluate")
            .args(args)
            .output()
            .unwrap()
    };
    let a = eval(&["--days", "30", "--json"]);
    assert!(a.status.success(), "{a:?}");
    assert_eq!(a.stdout, eval(&["--json", "--days", "30"]).stdout);
    let r: Value = serde_json::from_slice(&a.stdout).unwrap();
    assert!(r["scenarios"].as_array().unwrap().len() >= 2);
    assert_eq!(r["scenarios"][0]["fixed"]["metrics"]["logins"], 90);
    let text = String::from_utf8(eval(&[]).stdout).unwrap();
    for word in ["固定", "动态", "满理智", "基建", "达标"] {
        assert!(text.contains(word), "{text}");
    }
    assert_eq!(eval(&["--llm"]).status.code(), Some(2));
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}
