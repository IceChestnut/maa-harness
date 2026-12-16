use maa_harness::timeline::{self, simulate};
use serde_json::{Value, json};
use std::process::Command;

#[test]
fn k8_cli_reports_calendar_and_preserves_the_input() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rules.json");
    std::fs::write(&path, timeline::DEMO).unwrap();
    let invoke = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_maa-harness"))
            .current_dir(dir.path())
            .arg("simulate")
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        out.stdout
    };
    let text = String::from_utf8(invoke(&["--days", "2"])).unwrap();
    for marker in [
        "每日刷新",
        "活动开始  demo",
        "活动结束  demo",
        "芯片排班  PR-C-2",
    ] {
        assert!(text.contains(marker), "{marker}");
    }
    let report = invoke(&["rules.json", "--days", "30", "--json"]);
    assert_eq!(report, invoke(&["--days", "30", "--json"]));
    let v: Value = serde_json::from_slice(&report).unwrap();
    assert_eq!(v["login_count"], 90);
    assert_eq!(
        v["ticks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["calendar"]["reset"] == true)
            .count(),
        30
    );
    assert_eq!(std::fs::read(path).unwrap(), timeline::DEMO);
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
}

fn run(input: Value) -> Value {
    let data = serde_json::to_vec(&input).unwrap();
    serde_json::to_value(simulate(&data, None).unwrap()).unwrap()
}

fn basic() -> Value {
    json!({
        "start":"2024-01-01T02:00:00+08:00","days":1,"logins":["03:59","04:00"],
        "calendar":{"reset_at":"04:00","chip_days":{"PR-C-2":[1],"PR-D-1":[1],"PR-D-2":[1]}}
    })
}

fn window(id: &str, from: &str, to: &str, stage: &str) -> Value {
    json!({"id":id,"start":from,"end":to,"stages":[stage]})
}

fn ticks(input: Value) -> Vec<Value> {
    run(input)["ticks"].as_array().unwrap().clone()
}

#[test]
fn k1_before_reset_uses_previous_game_day_across_new_year() {
    let mut data = basic();
    data["calendar"]["reset_at"] = json!("05:30");
    data["logins"] = json!(["05:29", "05:30", "00:01"]);
    data["calendar"]["events"] = json!([window(
        "winter",
        "2023-12-30T10:00:00Z",
        "2024-01-03T10:00:00Z",
        "EV-7"
    )]);
    let rows = ticks(data);
    assert_eq!(rows.len(), 4);
    let start = &rows[0]["calendar"];
    assert_eq!(start["game_date"], "2023-12-31");
    assert_eq!(start["weekday"], 7);
    assert_eq!(start["reset"], false);
    assert_eq!(start["active_events"], json!(["winter"]));
    assert_eq!(start["started"], json!([]));
    assert_eq!(rows[1]["decision"]["stage"], "EV-7");
    assert_eq!(rows[2]["calendar"]["reset"], true);
    assert_eq!(rows[2]["calendar"]["weekday"], 1);
    assert_eq!(rows[3]["calendar"]["game_date"], "2024-01-01");
    assert_eq!(rows[3]["calendar"]["reset"], false);
}

#[test]
fn k2_rolls_chip_days_without_discarding_deficits() {
    let rows = ticks(basic());
    assert_eq!(rows[1]["decision"]["stage"], "1-7");
    assert_eq!(rows[2]["decision"]["stage"], "PR-C-2");
    assert_eq!(rows[1]["pending_chip_types"], 3);
    assert_eq!(rows[2]["pending_chip_types"], 3);
    assert_eq!(rows[1]["calendar"]["scheduled_chips"], json!([]));
    assert_eq!(
        rows[2]["calendar"]["scheduled_chips"],
        json!(["PR-C-2", "PR-D-1", "PR-D-2"])
    );
}

#[test]
fn k3_overlap_and_adjacent_windows_have_exact_boundaries() {
    let mut data = basic();
    data["logins"] = json!(["03:00", "04:00", "05:00", "06:00", "07:00"]);
    data["calendar"]["events"] = json!([
        window(
            "B",
            "2023-12-31T20:00:00Z",
            "2024-01-01T05:00:00+08:00",
            "EV-8"
        ),
        window(
            "A",
            "2024-01-01T03:00:00+08:00",
            "2024-01-01T06:00:00+08:00",
            "EV-7"
        ),
        window(
            "C",
            "2024-01-01T06:00:00+08:00",
            "2024-01-01T07:00:00+08:00",
            "EV-6"
        )
    ]);
    let rows = ticks(data.clone());
    assert_eq!(rows.len(), 6);
    let picks: Vec<_> = rows
        .iter()
        .filter_map(|r| r["decision"]["stage"].as_str())
        .collect();
    assert_eq!(picks, ["EV-7", "EV-8", "EV-7", "EV-6", "PR-C-2"]);
    assert_eq!(rows[2]["calendar"]["active_events"], json!(["A", "B"]));
    assert_eq!(rows[4]["calendar"]["ended"], json!(["A"]));
    assert_eq!(rows[4]["calendar"]["started"], json!(["C"]));
    data["calendar"]["events"].as_array_mut().unwrap().reverse();
    assert_eq!(rows, ticks(data));
}

#[test]
fn k4_refresh_and_change_coalesce_before_one_login() {
    let mut data = basic();
    data["sanity"] = json!({"current":10,"max":135});
    data["calendar"]["events"] = json!([window(
        "A",
        "2024-01-01T04:00:00+08:00",
        "2024-01-02T02:00:00+08:00",
        "EV-8"
    )]);
    data["changes"] = json!([{"at":"2023-12-31T20:00:00Z","spent":12,"drops":{"晶簇样本":7}}]);
    let result = run(data);
    assert_eq!(result["login_count"], 2);
    let rows = result["ticks"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert!(rows[0]["decision"].is_null());
    assert_eq!(rows[2]["calendar"]["reset"], true);
    assert_eq!(rows[2]["calendar"]["started"], json!(["A"]));
    assert_eq!(rows[2]["sanity"]["current"], 18);
    assert_eq!(rows[2]["sanity"]["spent"], 12);
    assert_eq!(rows[2]["decision"]["reason"], "no_route");
}

#[test]
fn k5_schedule_cannot_override_maintenance_or_auto_deploy() {
    let mut data = basic();
    data["changes"] = json!([
        {"at":"2024-01-01T02:00:00+08:00","open":{"PR-C-2":true}},
        {"at":"2024-01-01T04:00:00+08:00","open":{"PR-C-2":false}}
    ]);
    let mut snap: Value = serde_json::from_slice(maa_harness::reserves::DEMO).unwrap();
    snap["routes"][3]["auto_deploy"] = json!(false);
    data["snapshot"] = snap;
    let rows = ticks(data);
    assert_eq!(rows[1]["decision"]["stage"], "1-7");
    assert_eq!(rows[2]["decision"]["stage"], "PR-D-2");
}

#[test]
fn k6_rejects_invalid_configuration() {
    let a = window("A", "2024-01-01T09:00:00Z", "2024-01-01T10:00:00Z", "EV-8");
    for (key, bad) in [
        ("reset_at", json!("24:00")),
        ("chip_days", json!({"PR-C-2":[1,1]})),
        ("chip_days", json!({"PR-C-2":[0]})),
        ("chip_days", json!({"PR-Z-1":[2]})),
        ("chip_days", json!({"1-7":[3]})),
        ("chip_days", json!({"PR-C-2":[]})),
        ("events", json!([a, a])),
        (
            "events",
            json!([window(
                "x",
                "2024-01-02T03:00:00Z",
                "2024-01-02T03:00:00Z",
                "EV-7"
            )]),
        ),
        (
            "events",
            json!([window(
                "x",
                "2024-01-02T03:00:00Z",
                "2024-01-02T04:00:00Z",
                "PR-C-2"
            )]),
        ),
        ("events", json!(vec![a.clone(); 65])),
    ] {
        let mut data = basic();
        data["calendar"][key] = bad;
        assert!(
            simulate(&serde_json::to_vec(&data).unwrap(), None).is_err(),
            "{data}"
        );
    }
    let mut data = basic();
    data["changes"] = json!([{"at":"2024-01-01T04:00:00+08:00","period":"event"}]);
    assert_eq!(ticks(data.clone())[2]["period"], "event");
    data["calendar"]["events"] = json!([]);
    assert!(simulate(&serde_json::to_vec(&data).unwrap(), None).is_err());
}

#[test]
fn k7_matches_manual_week_and_preserves_legacy_shape() {
    let manual = include_bytes!("../examples/timeline/demo.json");
    let old: Value = serde_json::to_value(simulate(manual, None).unwrap()).unwrap();
    let new: Value = serde_json::to_value(simulate(timeline::DEMO, None).unwrap()).unwrap();
    assert_eq!(new["login_count"], 21);
    assert_eq!(old["sanity"], new["sanity"]);
    assert!(old["ticks"][0].get("calendar").is_none());
    let visits = |data: &Value| {
        data["ticks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| !t["decision"].is_null())
            .map(|t| {
                json!([
                    t["at"],
                    t["period"],
                    t["decision"],
                    t["pending_chip_types"],
                    t["sanity"]
                ])
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(visits(&old), visits(&new));
    assert_eq!(
        new["ticks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["calendar"]["reset"] == true)
            .count(),
        7
    );
}
