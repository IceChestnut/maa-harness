use maa_harness::{
    penguin::{MatrixEntry, MatrixSnapshot, rank_stages_for_item},
    rules::{
        AnnihilationMap, AnnihilationStatus, EventKind, EventSnapshot, EventStage,
        OperatorReadiness, RecruitCombo, StageKind, plan_annihilation, plan_event,
        plan_operator_notifications, select_recruit_combo,
    },
    stall::detect_stall,
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

#[test]
fn sidestory_first_run_blocks_switch_until_manual_and_combat_done() {
    let mut reminded = BTreeSet::new();
    reminded.insert("48h".to_owned());
    let snap = EventSnapshot {
        event_id: "ev-first".into(),
        kind: EventKind::SidestoryFirstRun,
        target_farm_stage: Some("EV-8".into()),
        stages: vec![
            EventStage {
                code: "EV-1".into(),
                kind: StageKind::Normal,
                prior_cleared_3star: false,
                rerun_mission_cleared: false,
            },
            EventStage {
                code: "TR-1".into(),
                kind: StageKind::Tr,
                prior_cleared_3star: false,
                rerun_mission_cleared: false,
            },
            EventStage {
                code: "EV-ST-1".into(),
                kind: StageKind::Story,
                prior_cleared_3star: false,
                rerun_mission_cleared: false,
            },
        ],
        hours_until_end: Some(20),
        shop_reminded_windows: reminded,
        story_collection_unlocked: false,
        story_collection_notified: false,
    };
    let plan = plan_event(&snap);
    assert_eq!(plan.first_clear_targets, vec!["EV-1"]);
    assert_eq!(plan.manual_stages, vec!["TR-1", "EV-ST-1"]);
    assert!(plan.switch_daily_to.is_none());
    assert!(
        plan.notifications
            .iter()
            .any(|n| n.category == "manual_required")
    );
    assert!(
        plan.notifications
            .iter()
            .any(|n| n.dedupe_key == "ev-first:shop:24h")
    );

    // Once all stages are cleared, switching daily farm is allowed.
    let mut done = snap;
    for stage in &mut done.stages {
        stage.prior_cleared_3star = true;
    }
    let done_plan = plan_event(&done);
    assert_eq!(done_plan.switch_daily_to.as_deref(), Some("EV-8"));
}

#[test]
fn sidestory_rerun_separates_first_clear_from_rerun_missions() {
    let snap = EventSnapshot {
        event_id: "ev-rerun".into(),
        kind: EventKind::SidestoryRerun,
        target_farm_stage: Some("EV-8".into()),
        stages: vec![
            EventStage {
                code: "EX-1".into(),
                kind: StageKind::Ex,
                prior_cleared_3star: false,
                rerun_mission_cleared: false,
            },
            EventStage {
                code: "EV-1".into(),
                kind: StageKind::Normal,
                prior_cleared_3star: true,
                rerun_mission_cleared: false,
            },
            EventStage {
                code: "EX-8-CM".into(),
                kind: StageKind::ExChallenge,
                prior_cleared_3star: true,
                rerun_mission_cleared: false,
            },
            EventStage {
                code: "EX-2".into(),
                kind: StageKind::Ex,
                prior_cleared_3star: true,
                rerun_mission_cleared: false,
            },
        ],
        hours_until_end: None,
        shop_reminded_windows: BTreeSet::new(),
        story_collection_unlocked: false,
        story_collection_notified: false,
    };
    let plan = plan_event(&snap);
    assert_eq!(plan.first_clear_targets, vec!["EX-1"]);
    assert_eq!(plan.rerun_mission_targets, vec!["EV-1", "EX-8-CM"]);
    assert!(plan.switch_daily_to.is_none());
}

#[test]
fn vignette_never_switches_daily_and_reminds_story_collection_once() {
    let mut snap = EventSnapshot {
        event_id: "vig-1".into(),
        kind: EventKind::Vignette,
        target_farm_stage: Some("VT-8".into()),
        stages: vec![EventStage {
            code: "VT-1".into(),
            kind: StageKind::Normal,
            prior_cleared_3star: true,
            rerun_mission_cleared: false,
        }],
        hours_until_end: None,
        shop_reminded_windows: BTreeSet::new(),
        story_collection_unlocked: false,
        story_collection_notified: false,
    };
    let first = plan_event(&snap);
    assert!(first.switch_daily_to.is_none());
    assert!(
        first
            .notifications
            .iter()
            .any(|n| n.category == "story_collection_unlock")
    );

    snap.story_collection_notified = true;
    let second = plan_event(&snap);
    assert!(
        !second
            .notifications
            .iter()
            .any(|n| n.category == "story_collection_unlock")
    );
}

#[test]
fn annihilation_notifies_reward_only_after_clear_and_deduplicates() {
    let maps = vec![
        AnnihilationMap {
            map_id: "ann-new".into(),
            status: AnnihilationStatus::Pending,
            reward_notified: false,
            reward_claimed: false,
        },
        AnnihilationMap {
            map_id: "ann-cleared".into(),
            status: AnnihilationStatus::Cleared,
            reward_notified: false,
            reward_claimed: false,
        },
        AnnihilationMap {
            map_id: "ann-done".into(),
            status: AnnihilationStatus::Cleared,
            reward_notified: true,
            reward_claimed: false,
        },
    ];
    let plan = plan_annihilation(&maps);
    assert_eq!(plan.first_clear_maps, vec!["ann-new"]);
    assert_eq!(plan.notifications.len(), 1);
    assert_eq!(
        plan.notifications[0].dedupe_key,
        "ann-cleared:first_clear_reward"
    );
}

#[test]
fn recruit_1star_exception_only_applies_to_3_or_4_star() {
    let low = vec![
        RecruitCombo {
            min_stars: 4,
            tags: vec!["特种".into()],
        },
        RecruitCombo {
            min_stars: 1,
            tags: vec!["支援机械".into()],
        },
    ];
    assert_eq!(select_recruit_combo(&low, true, true).unwrap().min_stars, 1);
    assert_eq!(
        select_recruit_combo(&low, true, false).unwrap().min_stars,
        4
    );

    let high = vec![
        RecruitCombo {
            min_stars: 6,
            tags: vec!["高级资深干员".into()],
        },
        RecruitCombo {
            min_stars: 1,
            tags: vec!["支援机械".into()],
        },
    ];
    assert_eq!(
        select_recruit_combo(&high, true, true).unwrap().min_stars,
        6
    );
}

#[test]
fn operator_ready_notification_is_deduplicated_and_descriptive() {
    let items = vec![
        OperatorReadiness {
            operator_id: "op-1".into(),
            operator_name: "星砂".into(),
            target_milestone: "E2_20".into(),
            materials_ready: true,
            chip_synthesis_note: Some("4x 先锋双芯片".into()),
            unlocks_copilots: vec!["EV-1/10001".into(), "EV-2/20003".into()],
            already_notified: false,
        },
        OperatorReadiness {
            operator_id: "op-2".into(),
            operator_name: "青岚".into(),
            target_milestone: "S3_M3".into(),
            materials_ready: true,
            chip_synthesis_note: None,
            unlocks_copilots: vec![],
            already_notified: true,
        },
    ];
    let notes = plan_operator_notifications(&items);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].dedupe_key, "op-1:E2_20");
    assert!(notes[0].message.contains("4x 先锋双芯片"));
    assert!(notes[0].message.contains("解锁作业 2 份"));
}

#[test]
fn stall_detector_catches_quickswitch_loop_and_resets_on_progress() {
    let loop_events = vec![
        json!({"kind": "SubTaskCompleted", "payload": {"details": {"task": "Open"}}}),
        json!({"kind": "SubTaskCompleted", "payload": {"details": {"task": "Open"}}}),
        json!({"kind": "SubTaskCompleted", "payload": {"details": {"task": "Open"}}}),
    ];
    let verdict = detect_stall(&loop_events, &["EnterFacility"], 3);
    assert!(verdict.stalled);
    assert_eq!(verdict.repeated_task.as_deref(), Some("Open"));

    let healthy = vec![
        json!({"kind": "SubTaskCompleted", "payload": {"details": {"task": "Open"}}}),
        json!({"kind": "SubTaskCompleted", "payload": {"details": {"task": "Open"}}}),
        json!({"kind": "SubTaskCompleted", "payload": {"details": {"task": "EnterFacility"}}}),
        json!({"kind": "SubTaskCompleted", "payload": {"details": {"task": "Open"}}}),
    ];
    assert!(!detect_stall(&healthy, &["EnterFacility"], 3).stalled);
}

#[test]
fn penguin_ranker_filters_small_samples_and_picks_lowest_sanity_per_item() {
    let snapshot = MatrixSnapshot {
        matrix: vec![
            MatrixEntry {
                stage_id: "noisy_event".into(),
                item_id: "30012".into(),
                quantity: 100,
                times: 10,
                start: None,
                end: None,
            },
            MatrixEntry {
                stage_id: "main_01-07".into(),
                item_id: "30012".into(),
                quantity: 1250,
                times: 1000,
                start: None,
                end: None,
            },
            MatrixEntry {
                stage_id: "ev_8".into(),
                item_id: "30012".into(),
                quantity: 2000,
                times: 1000,
                start: None,
                end: None,
            },
        ],
    };
    let mut costs = BTreeMap::new();
    costs.insert("noisy_event".into(), 6);
    costs.insert("main_01-07".into(), 6);
    costs.insert("ev_8".into(), 12);

    let ranked = rank_stages_for_item(&snapshot, "30012", &costs, 500);
    assert_eq!(ranked.len(), 2);
    assert_eq!(ranked[0].stage_id, "main_01-07");
    assert_eq!(ranked[1].stage_id, "ev_8");
}
