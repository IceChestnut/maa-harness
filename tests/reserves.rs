use maa_harness::reserves::{self, Period};
use serde_json::{Value, json};

fn demo() -> Value {
    serde_json::from_slice(reserves::DEMO).unwrap()
}
fn plan(snapshot: &Value, period: Period) -> Value {
    let data = serde_json::to_vec(snapshot).unwrap();
    serde_json::to_value(reserves::plan(&data, Some(period)).unwrap()).unwrap()
}

#[test]
fn r1_promotion_steps_only_for_owned_six_stars_below_goal() {
    let out = plan(&demo(), Period::Off);
    let goals = out["goals"].as_array().unwrap();
    let find = |name: &str| goals.iter().find(|g| g["name"] == name).unwrap();
    assert_eq!(goals.len(), 4);
    assert_eq!(find("初禾")["steps"], json!(["e1", "e2", "leveling"]));
    assert_eq!(find("星砂")["steps"], json!(["e2", "leveling"]));
    assert_eq!(find("青岚")["steps"], json!(["leveling"]));
    assert_eq!(find("远灯")["steps"], json!(["extra"]));
    let mut v = demo();
    v["box"]["operators"][2]["level"] = json!(20);
    let out = plan(&v, Period::Off);
    assert!(
        out["goals"]
            .as_array()
            .unwrap()
            .iter()
            .all(|g| g["name"] != "青岚")
    );
}

#[test]
fn r2_prioritize_real_unlocks_and_keep_low_demand_six_stars() {
    let mut v = demo();
    let out = plan(&v, Period::Off);
    assert_eq!(out["goals"][0]["name"], "星砂");
    assert_eq!(out["goals"][0]["copilots"], json!(["30001", "30002"]));
    assert_eq!(out["goals"][1]["name"], "远灯");
    assert_eq!(out["needs"]["研磨石"]["required"], 7);
    v["box"]["copilots"] = json!([]);
    let out = plan(&v, Period::Off);
    assert_eq!(out["goals"].as_array().unwrap().len(), 3);
    assert_eq!(out["needs"]["研磨石"]["required"], 4);
}

#[test]
fn r3_use_inventory_once_and_expand_only_missing_crafted_items() {
    let mut v = demo();
    let out = plan(&v, Period::Off);
    let needs = &out["needs"];
    assert_eq!(needs["先锋双芯片"]["missing"], 3);
    assert_eq!(needs["先锋芯片组"]["required"], 6);
    assert_eq!(needs["先锋芯片组"]["missing"], 4);
    assert_eq!(needs["芯片助剂"]["required"], 7);
    assert_eq!(needs["芯片助剂"]["missing"], 4);
    assert_eq!(needs["晶簇样本"]["required"], 8);
    assert_eq!(needs["晶簇样本"]["missing"], 7);
    v["inventory"]["先锋双芯片"] = json!(4);
    v["stock_targets"]["晶簇样本"] = json!(2);
    let out = plan(&v, Period::Off);
    assert!(out["needs"]["先锋芯片组"].is_null());
    assert_eq!(out["needs"]["芯片助剂"]["required"], 4);
    assert_eq!(out["needs"]["晶簇样本"]["required"], 5);
}

#[test]
fn r4_use_event_for_materials_and_defer_chip_farming() {
    let mut v = demo();
    let event = plan(&v, Period::Event);
    assert_eq!(event["decision"]["stage"], "EV-8");
    assert_eq!(event["needs"], plan(&v, Period::Off)["needs"]);
    v["inventory"]["晶簇样本"] = json!(8);
    assert_eq!(plan(&v, Period::Event)["decision"]["stage"], "EV-7");
    v["inventory"]["研磨石"] = json!(7);
    assert_eq!(plan(&v, Period::Event)["decision"]["stage"], "EV-6");
}

#[test]
fn r5_chips_before_fallback_and_recompute_from_stock() {
    let mut v = demo();
    assert_eq!(plan(&v, Period::Off)["decision"]["stage"], "PR-C-2");
    v["inventory"]["先锋芯片组"] = json!(6);
    assert_eq!(plan(&v, Period::Off)["decision"]["stage"], "PR-D-1");
    v["inventory"]["近卫芯片"] = json!(5);
    assert_eq!(plan(&v, Period::Off)["decision"]["stage"], "PR-D-2");
    v["inventory"]["近卫芯片组"] = json!(8);
    assert_eq!(plan(&v, Period::Off)["decision"]["stage"], "1-7");
}

#[test]
fn r6_skip_closed_and_unavailable_stages_and_surface_unknowns() {
    let mut v = demo();
    v["routes"][5]["open"] = json!(false);
    v["routes"][3]["auto_deploy"] = json!(false);
    assert_eq!(plan(&v, Period::Off)["decision"]["stage"], "PR-D-2");
    v["routes"][4]["open"] = json!(false);
    v["routes"][6]["open"] = json!(false);
    assert!(plan(&v, Period::Off)["decision"]["stage"].is_null());
    for field in [
        "/inventory/先锋芯片组",
        "/box/operators/1/rarity",
        "/box/operators/0/level",
        "/costs/星砂/e2",
    ] {
        let mut v = demo();
        let (parent, key) = field.rsplit_once('/').unwrap();
        v.pointer_mut(parent)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove(key);
        let out = plan(&v, Period::Off);
        assert!(!out["review"].as_array().unwrap().is_empty(), "{field}");
        assert!(out["decision"]["stage"].is_null());
    }
}

#[test]
fn r7_reject_invalid_recipe_and_duplicate_stage() {
    let mut v = demo();
    v["recipes"]["先锋双芯片"] = json!({"先锋双芯片":2});
    assert!(reserves::plan(&serde_json::to_vec(&v).unwrap(), None).is_err());
    let mut v = demo();
    v["routes"][0]["stage"] = json!("1-7");
    assert!(reserves::plan(&serde_json::to_vec(&v).unwrap(), None).is_err());
}

#[test]
fn r3_same_profession_allocates_existing_dual_chips_to_the_urgent_operator_once() {
    let mut v = demo();
    v["costs"]["初禾"]["e2"] = json!({"先锋双芯片":4});
    v["inventory"]["先锋双芯片"] = json!(5);
    let out = plan(&v, Period::Off);
    let needs = &out["needs"];
    assert_eq!(needs["先锋双芯片"]["required"], 8);
    assert_eq!(needs["先锋双芯片"]["first_for"], "初禾");
    assert_eq!(needs["先锋芯片组"]["required"], 6);
    assert_eq!(needs["先锋芯片组"]["missing"], 4);
    assert_eq!(needs["芯片助剂"]["required"], 3);
    v["inventory"]["先锋双芯片"] = json!(1);
    let out = plan(&v, Period::Off);
    assert_eq!(out["needs"]["先锋芯片组"]["required"], 14);
    assert_eq!(out["needs"]["先锋双芯片"]["first_for"], "星砂");
}

#[test]
fn r5_keep_closed_chip_deficits_while_using_a_temporary_fallback() {
    let mut v = demo();
    for route in v["routes"].as_array_mut().unwrap() {
        if route["kind"] == "chip" {
            route["open"] = json!(false);
        }
    }
    let out = plan(&v, Period::Off);
    assert_eq!(out["decision"]["reason"], "fallback");
    assert_eq!(out["chip_queue"].as_array().unwrap().len(), 3);
    v["routes"].as_array_mut().unwrap().push(
        json!({"stage":"DEMO-3","kind":"regular","item":"研磨石","open":true,"auto_deploy":true}),
    );
    assert_eq!(plan(&v, Period::Off)["decision"]["stage"], "DEMO-3");
    v["routes"][5]["open"] = json!(true);
    assert_eq!(plan(&v, Period::Off)["decision"]["stage"], "PR-C-2");
}

#[test]
fn r6_absent_inventory_is_not_zero_and_event_never_routes_to_chip_stages() {
    let mut v = demo();
    v["inventory"].as_object_mut().unwrap().remove("先锋双芯片");
    let out = plan(&v, Period::Off);
    assert_eq!(out["decision"]["reason"], "needs_review");
    assert!(out["needs"]["先锋双芯片"]["missing"].is_null());
    assert!(out["needs"]["先锋芯片组"].is_null());
    v["inventory"]["先锋双芯片"] = json!(0);
    for route in v["routes"].as_array_mut().unwrap() {
        if route["kind"] == "event" {
            route["open"] = json!(false);
        }
    }
    assert_eq!(plan(&v, Period::Event)["decision"]["reason"], "no_route");
}
