use maa_harness::matching::{Status, analyze};
use serde_json::{Value, json};

fn input(slots: Value) -> Value {
    json!({"operators":[
        {"name":"A","owned":true,"elite":2,"level":1,"mastery":{"S1":3},"modules":{"X":1}},
        {"name":"B","owned":true},{"name":"C","owned":false}
    ], "copilots":[{"id":"a","stage":"1","rating":90,"slots":slots}]})
}

fn evaluate(slots: Value) -> Status {
    analyze(&serde_json::to_vec(&input(slots)).unwrap(), &[])
        .unwrap()
        .plans[0]
        .status
}

#[test]
fn b1_compare_elite_before_level_and_exact_upgrade_keys() {
    assert_eq!(
        evaluate(json!([[{"name":"A","elite":1,"level":80}]])),
        Status::Ready
    );
    assert_eq!(
        evaluate(json!([[{"name":"A","elite":2,"level":2}]])),
        Status::Blocked
    );
    assert_eq!(
        evaluate(json!([[{"name":"A","mastery":{"S1":3}}]])),
        Status::Ready
    );
    assert_eq!(
        evaluate(json!([[{"name":"A","mastery":{"S2":1}}]])),
        Status::Unknown
    );
    assert_eq!(
        evaluate(json!([[{"name":"A","modules":{"X":2}}]])),
        Status::Blocked
    );
    assert_eq!(
        evaluate(json!([[{"name":"A","modules":{"Y":1}}]])),
        Status::Unknown
    );
    assert_eq!(evaluate(json!([[{"name":"C"}]])), Status::Blocked);
    assert_eq!(evaluate(json!([[{"name":"D"}]])), Status::Unknown);
}

#[test]
fn b2_reassigns_early_choices_and_never_double_books() {
    let v = input(json!([[{"name":"A"},{"name":"B"}],[{"name":"A"}]]));
    let report = analyze(&serde_json::to_vec(&v).unwrap(), &[]).unwrap();
    assert_eq!(report.plans[0].team, ["B", "A"]);
    assert_eq!(
        evaluate(json!([[{"name":"A"}],[{"name":"A"}]])),
        Status::Blocked
    );
}

#[test]
fn b2_all_three_by_three_squads_agree_with_exhaustive_search() {
    // Seven nonempty subsets per slot, six possible complete assignments.
    let names = ["A", "B", "C"];
    let permutations = [
        [1, 2, 4],
        [1, 4, 2],
        [2, 1, 4],
        [2, 4, 1],
        [4, 1, 2],
        [4, 2, 1],
    ];
    for first in 1..8 {
        for second in 1..8 {
            for third in 1..8 {
                let masks = [first, second, third];
                let possible = permutations.iter().any(|assignment| {
                    masks
                        .iter()
                        .zip(assignment)
                        .all(|(mask, bit)| mask & bit != 0)
                });
                let slots = masks.map(|mask| {
                    names
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| mask & (1 << i) != 0)
                        .map(|(_, name)| json!({"name":name}))
                        .collect::<Vec<_>>()
                });
                let mut v = input(json!(slots));
                v["operators"][2]["owned"] = json!(true);
                let result = analyze(&serde_json::to_vec(&v).unwrap(), &[]).unwrap();
                let plan = &result.plans[0];
                assert_eq!(plan.status == Status::Ready, possible, "{masks:?}");
                assert_eq!(plan.slot_conflict, !possible);
                if possible {
                    assert_eq!(
                        plan.team
                            .iter()
                            .collect::<std::collections::BTreeSet<_>>()
                            .len(),
                        3
                    );
                    for (slot, name) in plan.slots.iter().zip(&plan.team) {
                        assert!(slot.iter().any(|c| &c.name == name));
                    }
                }
            }
        }
    }
}

#[test]
fn b3_known_assignment_precedes_unknown_and_impossible_stays_blocked() {
    assert_eq!(
        evaluate(json!([[{"name":"D"},{"name":"A"}]])),
        Status::Ready
    );
    assert_eq!(
        evaluate(json!([[{"name":"C"}],[{"name":"D"}]])),
        Status::Blocked
    );
    assert_eq!(
        evaluate(json!([[{"name":"B","elite":2},{"name":"A"}],[{"name":"A"}]])),
        Status::Unknown
    );
}

#[test]
fn b6_rejects_invalid_samples_and_conflicting_duplicates() {
    let base = input(json!([[{"name":"A"}]]));
    let mut data = base.clone();
    data["copilots"]
        .as_array_mut()
        .unwrap()
        .push(base["copilots"][0].clone());
    assert_eq!(
        analyze(&serde_json::to_vec(&data).unwrap(), &[])
            .unwrap()
            .plans
            .len(),
        1
    );
    data["copilots"][1]["rating"] = json!(50);
    assert!(analyze(&serde_json::to_vec(&data).unwrap(), &[]).is_err());
    for (field, bad) in [
        ("/copilots/0/slots", json!([[]])),
        ("/copilots/0/rating", json!(101)),
        ("/operators/0/level", json!(0)),
        ("/operators/1/name", json!("A")),
        ("/copilots/0/slots/0/0", json!({"name":"A","levle":22})),
        ("/copilots/0/slots/0/0", json!({"name":"A","level":22})),
    ] {
        let mut data = base.clone();
        *data.pointer_mut(field).unwrap() = bad;
        assert!(
            analyze(&serde_json::to_vec(&data).unwrap(), &[]).is_err(),
            "{field}"
        );
    }
}
