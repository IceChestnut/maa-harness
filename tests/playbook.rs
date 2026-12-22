use maa_harness::playbook::Playbook;

#[test]
fn default_template_validates_and_enforces_safety_defaults() {
    let pb = Playbook::default_template();
    pb.validate().unwrap();
    assert_eq!(pb.game, "arknights");
    assert!(!pb.safety.allow_stone);
    assert!(!pb.safety.allow_sanity_potion);

    let steps = pb.preview_daily_steps(None);
    assert_eq!(
        steps,
        vec![
            "StartUp",
            "Recruit",
            "Fight(1-7)",
            "Infrast",
            "Mall",
            "Award"
        ]
    );

    let tasks = pb.build_daily_tasks(None);
    let fight = tasks
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["type"] == "Fight")
        .expect("Fight task present");
    assert_eq!(fight["params"]["stage"], "1-7");
    assert_eq!(fight["params"]["stone"], 0);
    assert_eq!(fight["params"]["medicine"], 0);
}

#[test]
fn event_stage_and_override_take_precedence_and_fight_can_be_disabled() {
    let mut pb = Playbook::default_template();
    pb.farming.event_stage = Some("EV-8".into());
    assert_eq!(pb.effective_stage(None).as_deref(), Some("EV-8"));
    assert_eq!(
        pb.effective_stage(Some("PR-C-2")).as_deref(),
        Some("PR-C-2")
    );

    pb.daily.fight = false;
    let steps = pb.preview_daily_steps(None);
    assert!(!steps.iter().any(|s| s.starts_with("Fight")));
    let tasks = pb.build_daily_tasks(None);
    assert!(
        !tasks
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["type"] == "Fight")
    );
}

#[test]
fn validation_rejects_invalid_schema_version_or_recruit_times() {
    let mut bad_ver = Playbook::default_template();
    bad_ver.schema_version = 99;
    assert!(bad_ver.validate().is_err());

    let mut bad_times = Playbook::default_template();
    bad_times.daily.recruit_times = 9;
    assert!(bad_times.validate().is_err());
}
