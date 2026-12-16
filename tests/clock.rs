use maa_harness::{
    agent::{Offline, Session},
    clock::{Clock, VirtualClock},
};

#[test]
fn t1_only_moves_forward_and_failed_jumps_are_atomic() {
    let mut clock = VirtualClock::new(10);
    clock.advance_by(5).unwrap();
    clock.advance_to(15).unwrap();
    assert_eq!(clock.now_ms(), 15);
    assert!(clock.advance_to(14).is_err());
    assert!(clock.advance_by(u64::MAX).is_err());
    assert_eq!(clock.now_ms(), 15);
    clock.advance_to(u64::MAX).unwrap();
    assert!(clock.advance_by(1).is_err());
    assert_eq!(clock.now_ms(), u64::MAX);
}

#[test]
fn t2_sessions_use_independent_business_clocks() {
    let mut a = Session::default();
    let mut b = Session::default();
    let mut first = VirtualClock::new(1000);
    let second = VirtualClock::new(0);
    a.advance_with_clock(&mut Offline, &first).unwrap();
    b.advance_with_clock(&mut Offline, &second).unwrap();
    first.advance_by(30 * 24 * 60 * 60 * 1000).unwrap();
    a.advance_with_clock(&mut Offline, &first).unwrap();
    assert_eq!(a.events[0].timestamp_ms, 1000);
    assert_eq!(a.events[1].timestamp_ms, 2_592_001_000);
    assert_eq!(a.game.state.last_updated, first.now_ms());
    assert_eq!(b.game.state.last_updated, 0);
    assert_eq!(b.events[0].timestamp_ms, 0);
}
