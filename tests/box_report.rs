use serde_json::{Value, json};
use std::{fs, process::Command};

#[test]
fn b5_recommendations_change_when_a_single_requirement_is_met() {
    let mut data: Value = serde_json::from_str(include_str!("../examples/box/demo.json")).unwrap();
    data["operators"][2]["mastery"]["S3"] = json!(3);
    let updated = report(&[], Some(&data));
    assert_eq!(updated["shortlist"]["EV-1"][0], "10005");
    let gains = updated["training"]
        .as_array()
        .unwrap()
        .iter()
        .find(|op| op["name"] == "远灯")
        .unwrap();
    assert_eq!(gains["unlocks"].as_array().unwrap().len(), 1);
    assert_eq!(gains["unlocks"][0]["id"], "20004");
    data["operators"][2]["level"] = json!(60);
    let trained = report(&[], Some(&data));
    assert_eq!(trained["shortlist"]["EV-2"][0], "20004");
    assert!(
        trained["training"]
            .as_array()
            .unwrap()
            .iter()
            .all(|op| op["name"] != "远灯")
    );
}

fn report(args: &[&str], input: Option<&Value>) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_maa-harness"));
    cmd.current_dir(dir.path())
        .args(["match-copilots", "--json"]);
    if let Some(data) = input {
        fs::write(dir.path().join("sample.json"), data.to_string()).unwrap();
        cmd.arg("sample.json");
    }
    let output = cmd.args(args).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        dir.path().read_dir().unwrap().count(),
        usize::from(input.is_some())
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn b4_excludes_before_cutoff_and_does_not_rank_unknowns() {
    let base = report(&[], None);
    assert_eq!(
        base["shortlist"]["EV-1"],
        json!(["10001", "10002", "10003"])
    );
    assert_eq!(
        base["shortlist"]["EV-2"],
        json!(["20001", "20002", "20003"])
    );
    let result = report(&["--exclude", "10001", "--exclude", "10002"], None);
    assert_eq!(result["shortlist"]["EV-1"], json!(["10003", "10004"]));
    let mut data: Value = serde_json::from_str(include_str!("../examples/box/demo.json")).unwrap();
    data["copilots"].as_array_mut().unwrap().reverse();
    assert_eq!(base, report(&[], Some(&data)));
}

#[test]
fn b5_counts_distinct_unlocks_not_mentions() {
    let mut data: Value = serde_json::from_str(include_str!("../examples/box/demo.json")).unwrap();
    let duplicate = data["copilots"][4].clone();
    let plans = data["copilots"].as_array_mut().unwrap();
    plans.push(duplicate);
    // One has a ready replacement, one needs two upgrades, one also lacks data.
    for (id, slots) in [
        (
            "replacement",
            json!([[{"name":"远灯","mastery":{"S3":3}},{"name":"青岚"}]]),
        ),
        (
            "double",
            json!([[{"name":"远灯","mastery":{"S3":3}}],[{"name":"星砂","elite":2}]]),
        ),
        (
            "unknown",
            json!([[{"name":"远灯","mastery":{"S3":3},"modules":{"Y":2}}]]),
        ),
    ] {
        plans.push(json!({"id":id,"slots":slots,"stage":"EV-3","rating":100}));
    }
    let result = report(&[], Some(&data));
    let top = &result["training"][0];
    assert_eq!(top["name"], "远灯");
    assert_eq!(top["appearances"], 5);
    assert_eq!(top["stages"], json!(["EV-1", "EV-2"]));
    let ids: Vec<_> = top["unlocks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["10005", "20004"]);
    assert_eq!(top["unlocks"][0]["gaps"][0]["field"], "mastery.S3");
    assert_eq!(result["training"].as_array().unwrap().len(), 2);
    let excluded = report(&["--exclude", "10005", "--exclude", "20004"], Some(&data));
    assert_eq!(excluded["training"].as_array().unwrap().len(), 1);
    assert_eq!(excluded["training"][0]["name"], "星砂");
}

#[test]
fn b6_cli_rejects_malformed_or_large_input_and_bad_flags() {
    let dir = tempfile::tempdir().unwrap();
    for bytes in [vec![b'{'], vec![b' '; 2 * 1024 * 1024 + 1]] {
        fs::write(dir.path().join("bad.json"), bytes).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_maa-harness"))
            .current_dir(dir.path())
            .args(["match-copilots", "bad.json"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
    }
    for flag in ["--llm", "--exclude"] {
        let out = Command::new(env!("CARGO_BIN_EXE_maa-harness"))
            .args(["match-copilots", flag])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
    }
}
