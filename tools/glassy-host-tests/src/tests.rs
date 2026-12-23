//! Host tests for the Glassy fixed-step clock, spring integration and math.

use crate::glassy::config::SpringSettings;
use crate::glassy::math::{self, Easing};
use crate::glassy::subengines::spring::Spring;
use crate::glassy::time::EngineClock;

const EPS: f32 = 1e-6;

#[test]
fn clock_first_tick_reports_zero_delta() {
    let mut clock = EngineClock::with_defaults();
    clock.start(1_000);
    let timing = clock.tick(1_000);
    assert_eq!(timing.delta_ms, 0.0);
    assert_eq!(timing.fixed_steps, 0);
    assert_eq!(timing.frame_index, 1);
    assert!(!timing.resumed);
}

#[test]
fn clock_produces_fixed_steps_and_interpolation() {
    let mut clock = EngineClock::with_defaults();
    clock.start(0);
    clock.set_fixed_step_ms(10.0);
    clock.tick(0); // prime
    let timing = clock.tick(25);
    assert_eq!(timing.fixed_steps, 2);
    assert!((timing.interpolation - 0.5).abs() < EPS, "{}", timing.interpolation);
    assert!((timing.fixed_step_secs - 0.01).abs() < EPS);
}

#[test]
fn clock_ignores_backwards_time() {
    let mut clock = EngineClock::with_defaults();
    clock.start(0);
    clock.tick(500);
    let timing = clock.tick(100);
    // Backwards time is a zero delta; already accumulated time may still be
    // drained into fixed steps.
    assert_eq!(timing.delta_ms, 0.0);
}

#[test]
fn clock_suspend_and_resume_report_no_delta() {
    let mut clock = EngineClock::with_defaults();
    clock.start(0);
    clock.tick(0);
    clock.suspend();
    let suspended = clock.tick(100);
    assert_eq!(suspended.delta_ms, 0.0);
    clock.resume();
    let resumed = clock.tick(200);
    assert!(resumed.resumed);
    assert_eq!(resumed.delta_ms, 0.0);
}

#[test]
fn clock_caps_fixed_steps_per_frame() {
    let mut clock = EngineClock::with_defaults();
    clock.start(0);
    clock.set_fixed_step_ms(10.0);
    clock.tick(0);
    // A huge stall must not run an unbounded number of steps.
    let timing = clock.tick(10_000);
    assert!(timing.fixed_steps <= 8, "steps={}", timing.fixed_steps);
}

fn critically_damped() -> SpringSettings {
    SpringSettings {
        stiffness: 100.0,
        damping: 20.0, // 2 * sqrt(k * m)
        mass: 1.0,
        rest_threshold: 0.01,
        max_substep_secs: 1.0 / 240.0,
        max_velocity: 10_000.0,
    }
}

#[test]
fn spring_converges_to_target_without_overshoot() {
    let mut spring = Spring::new(0.0, critically_damped());
    spring.set_target(100.0);
    let mut max_value: f32 = 0.0;
    for _ in 0..2_000 {
        max_value = max_value.max(spring.value());
        if !spring.step(1.0 / 120.0) {
            break;
        }
    }
    assert!((spring.value() - 100.0).abs() < 0.1, "value={}", spring.value());
    assert!(max_value < 100.5, "overshoot: {max_value}");
    assert!(spring.is_settled());
}

#[test]
fn spring_is_deterministic_for_the_same_dt_sequence() {
    let mut a = Spring::new(0.0, SpringSettings::responsive());
    let mut b = Spring::new(0.0, SpringSettings::responsive());
    a.set_target(50.0);
    b.set_target(50.0);
    for _ in 0..300 {
        a.step(1.0 / 90.0);
        b.step(1.0 / 90.0);
        assert_eq!(a.value(), b.value());
        assert_eq!(a.velocity(), b.velocity());
    }
}

#[test]
fn spring_velocity_decays_and_settles() {
    let mut spring = Spring::with_velocity(0.0, 500.0, SpringSettings::responsive());
    spring.set_target(0.0);
    for _ in 0..4_000 {
        if !spring.step(1.0 / 120.0) {
            break;
        }
    }
    assert!(spring.is_settled());
    assert!(spring.velocity().abs() < 1.0, "v={}", spring.velocity());
}

#[test]
fn spring_snap_jumps_to_target() {
    let mut spring = Spring::new(0.0, SpringSettings::responsive());
    spring.set_target(42.0);
    spring.snap();
    assert!((spring.value() - 42.0).abs() < EPS);
    assert!(spring.is_settled());
}

#[test]
fn spring_damping_ratio_matches_the_definition() {
    let spring = Spring::new(0.0, critically_damped());
    assert!((spring.damping_ratio() - 1.0).abs() < 1e-3, "{}", spring.damping_ratio());
}

#[test]
fn math_helpers_hold_their_contracts() {
    assert_eq!(math::clamp(5.0, 0.0, 1.0), 1.0);
    assert_eq!(math::clamp(-1.0, 0.0, 1.0), 0.0);
    assert_eq!(math::clamp01(0.25), 0.25);

    assert_eq!(math::smoothstep(0.0, 1.0, 0.0), 0.0);
    assert_eq!(math::smoothstep(0.0, 1.0, 1.0), 1.0);
    let mid = math::smoothstep(0.0, 1.0, 0.5);
    assert!((mid - 0.5).abs() < EPS);

    assert_eq!(math::lerp(10.0, 20.0, 0.0), 10.0);
    assert_eq!(math::lerp(10.0, 20.0, 1.0), 20.0);

    assert!((math::wrap01(1.25) - 0.25).abs() < EPS);
    assert_eq!(math::finite_or(f32::NAN, 7.0), 7.0);

    for seed in 0..1_000u64 {
        let unit = math::hash_unit(seed);
        assert!((0.0..1.0).contains(&unit));
    }
}

#[test]
fn easing_endpoints_and_monotonicity() {
    let easing = Easing::Linear;
    assert!((easing.evaluate(0.0) - 0.0).abs() < EPS);
    assert!((easing.evaluate(1.0) - 1.0).abs() < EPS);
    let mut previous = f32::NEG_INFINITY;
    for step in 0..=100 {
        let value = easing.evaluate(step as f32 / 100.0);
        assert!(value >= previous - EPS, "non-monotonic at {step}");
        previous = value;
    }
}
