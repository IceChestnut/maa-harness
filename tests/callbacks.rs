use maa_harness::callbacks::{parse_depot_events, parse_operbox_events};
use serde_json::json;

#[test]
fn depot_parser_uses_final_done_snapshot_and_filters_material_ids() {
    let events = vec![
        json!({
            "kind": "SubTaskExtraInfo",
            "payload": {
                "what": "DepotInfo",
                "details": {
                    "done": false,
                    "data": "{\"2001\":100}"
                }
            }
        }),
        json!({
            "kind": "SubTaskExtraInfo",
            "payload": {
                "what": "DepotInfo",
                "details": {
                    "done": true,
                    "data": "{\"2001\":77000,\"30011\":5993,\"mod_unlock_token\":683,\"ignored_str\":\"abc\"}"
                }
            }
        }),
    ];

    let snap = parse_depot_events(&events).unwrap();
    assert_eq!(snap.items.get("2001"), Some(&77000));
    assert_eq!(snap.items.get("30011"), Some(&5993));
    assert_eq!(snap.items.get("mod_unlock_token"), Some(&683));
    assert!(!snap.items.contains_key("ignored_str"));

    let mats = snap.material_items();
    assert_eq!(mats.len(), 2);
    assert_eq!(mats.get("2001"), Some(&77000));
    assert_eq!(mats.get("30011"), Some(&5993));
    assert!(!mats.contains_key("mod_unlock_token"));
}

#[test]
fn depot_parser_rejects_incomplete_or_malformed_stream() {
    let incomplete = vec![json!({
        "kind": "SubTaskExtraInfo",
        "payload": {
            "what": "DepotInfo",
            "details": { "done": false, "data": "{\"2001\":1}" }
        }
    })];
    assert!(parse_depot_events(&incomplete).is_err());

    let bad_json = vec![json!({
        "kind": "SubTaskExtraInfo",
        "payload": {
            "what": "DepotInfo",
            "details": { "done": true, "data": "{not json" }
        }
    })];
    assert!(parse_depot_events(&bad_json).is_err());
}

#[test]
fn operbox_parser_uses_done_snapshot_and_checks_1star_potential() {
    let events = vec![
        json!({
            "kind": "SubTaskExtraInfo",
            "payload": {
                "what": "OperBoxInfo",
                "details": { "done": false, "all_opers": [], "own_opers": [] }
            }
        }),
        json!({
            "kind": "SubTaskExtraInfo",
            "payload": {
                "what": "OperBoxInfo",
                "details": {
                    "done": true,
                    "all_opers": [
                        {
                            "id": "char_285_medic2",
                            "name": "Lancet-2",
                            "name_en": "Lancet-2",
                            "own": true,
                            "rarity": 1
                        },
                        {
                            "id": "char_002_amiya",
                            "name": "阿米娅",
                            "own": true,
                            "rarity": 5
                        }
                    ],
                    "own_opers": [
                        {
                            "id": "char_285_medic2",
                            "name": "Lancet-2",
                            "own": true,
                            "rarity": 1,
                            "elite": 0,
                            "level": 30,
                            "potential": 4
                        }
                    ]
                }
            }
        }),
    ];

    let mut snap = parse_operbox_events(&events).unwrap();
    assert_eq!(snap.all_opers.len(), 2);
    assert_eq!(snap.own_opers.len(), 1);
    assert!(snap.has_unmaxed_1star());

    snap.own_opers[0].potential = 6;
    assert!(!snap.has_unmaxed_1star());

    snap.all_opers[0].own = false;
    assert!(snap.has_unmaxed_1star());
}

#[test]
fn operbox_parser_rejects_missing_done_or_fields() {
    let incomplete = vec![json!({
        "kind": "SubTaskExtraInfo",
        "payload": {
            "what": "OperBoxInfo",
            "details": { "done": false, "all_opers": [], "own_opers": [] }
        }
    })];
    assert!(parse_operbox_events(&incomplete).is_err());

    let missing_own = vec![json!({
        "kind": "SubTaskExtraInfo",
        "payload": {
            "what": "OperBoxInfo",
            "details": { "done": true, "all_opers": [] }
        }
    })];
    assert!(parse_operbox_events(&missing_own).is_err());
}

#[test]
#[ignore = "requires local .work/admin-validation real callback samples"]
fn parses_local_real_depot_and_operbox_samples() {
    let read_events = |path: &str| -> Vec<serde_json::Value> {
        let bytes = std::fs::read(path).expect("sample file present");
        let root: serde_json::Value = serde_json::from_slice(&bytes).expect("valid json");
        root["events"].as_array().cloned().expect("events array")
    };

    let depot_events = read_events(".work/admin-validation/handoff-depot-events.json");
    let depot = parse_depot_events(&depot_events).expect("depot snapshot parses");
    assert_eq!(depot.items.len(), 90);
    assert!(depot.material_items().len() < depot.items.len());

    let operbox_events = read_events(".work/admin-validation/handoff-operbox-events.json");
    let operbox = parse_operbox_events(&operbox_events).expect("operbox snapshot parses");
    assert_eq!(operbox.all_opers.len(), 473);
    assert_eq!(operbox.own_opers.len(), 429);
}
