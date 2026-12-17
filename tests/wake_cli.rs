use maa_harness::timeline::{self, wake};
use serde_json::{Value, json};
use std::{fs, process::Command};

fn replay(v: &Value) -> Value {
    let bytes = serde_json::to_vec(v).unwrap();
    serde_json::to_value(timeline::simulate(&bytes, None).unwrap()).unwrap()
}

#[test]
fn e5_recommendations_cannot_see_future_observations() {
    let standalone: Value = serde_json::from_slice(wake::DEMO).unwrap();
    let mut v = json!({
        "start":standalone["now"],"days":1,"logins":["12:10","14:00","20:00"],
        "wake":standalone["policy"],"sanity":{"current":82,"max":135},
        "changes":[
            {"at":standalone["now"],"spent":10,"base_due":standalone["base_due"]},
            {"at":"2026-12-17T13:10:00+08:00","base_due":"2026-12-17T16:00:00+08:00"}
        ]
    });
    let result = replay(&v);
    let first = &result["ticks"][0]["next_wake"];
    assert_eq!(
        *first,
        serde_json::to_value(wake::recommend(wake::DEMO).unwrap()).unwrap()
    );
    assert!(result["ticks"][1].get("next_wake").is_none());
    assert_eq!(result["ticks"][2]["next_wake"]["mode"], "mixed");
    v["changes"][1]["at"] = json!("2026-12-17T13:45:00+08:00");
    let later = replay(&v);
    assert_eq!(later["ticks"][0]["next_wake"], *first);
    assert_eq!(
        later["ticks"][2]["next_wake"]["at"],
        "2026-12-17T15:50:00+08:00"
    );
    assert_eq!(later["login_count"], 3);
    assert_eq!(later["sanity"], result["sanity"]);
}

#[test]
fn e6_cli_is_read_only_and_rejects_unexpected_parameters() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sample.json");
    fs::write(&path, wake::DEMO).unwrap();
    let cli = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_maa-harness"))
            .current_dir(dir.path())
            .arg("next-wake")
            .args(args)
            .output()
            .unwrap()
    };
    let a = cli(&["sample.json", "--json"]);
    assert!(a.status.success(), "{a:?}");
    assert_eq!(a.stdout, cli(&["--json"]).stdout);
    assert_eq!(cli(&["--llm"]).status.code(), Some(2));
    assert_eq!(cli(&["missing.json"]).status.code(), Some(1));
    let text = String::from_utf8(cli(&[]).stdout).unwrap();
    for label in ["18:18", "18:28", "18:40", "理智", "基建"] {
        assert!(text.contains(label), "{text}");
    }
    assert_eq!(fs::read(path).unwrap(), wake::DEMO);
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
}

#[test]
fn e7_timeline_and_agenda_match_without_adding_logins() {
    let mut data: Value = serde_json::from_slice(timeline::DEMO).unwrap();
    let full = replay(&data);
    let agenda = timeline::plan_days(&serde_json::to_vec(&data).unwrap(), None).unwrap();
    let agenda = serde_json::to_value(agenda).unwrap();
    let suggestions: Vec<_> = agenda["days"]
        .as_object()
        .unwrap()
        .values()
        .flat_map(|visits| visits.as_array().unwrap())
        .map(|v| v["next_wake"].clone())
        .collect();
    let ticks: Vec<_> = full["ticks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t.get("next_wake").cloned())
        .collect();
    assert_eq!(suggestions.len(), 21);
    assert_eq!(ticks, suggestions);
    assert_eq!(ticks[1]["mode"], "dynamic");
    assert_eq!(ticks[1]["at"], "2026-12-16T22:40:00+08:00");
    data.as_object_mut().unwrap().remove("wake");
    for change in data["changes"].as_array_mut().unwrap() {
        change.as_object_mut().unwrap().remove("base_due");
    }
    let old = replay(&data);
    assert_eq!(old["sanity"], full["sanity"]);
    assert_eq!(old["login_count"], full["login_count"]);
    for (a, b) in old["ticks"]
        .as_array()
        .unwrap()
        .iter()
        .zip(full["ticks"].as_array().unwrap())
    {
        assert!(a.get("next_wake").is_none());
        assert_eq!(a["at"], b["at"]);
        assert_eq!(a["decision"], b["decision"]);
    }
}
