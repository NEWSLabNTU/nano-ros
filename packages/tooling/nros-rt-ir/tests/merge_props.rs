//! Property tests on the merge arithmetic: `release_model` over generated
//! rules and inputs, and M4's window bound past the three inputs the Kani
//! harnesses (`src/merge/proofs.rs`) cover exhaustively.
//!
//! - Totality: every rule over every input shape returns a model or names
//!   what is missing, and never panics.
//! - Monotonicity: raising any input's jitter never yields a tighter release
//!   (`Released::leq`), which is what the response-time fixed point needs to
//!   settle.
//! - M4 over n inputs: `approximate` matches exactly when the window is at
//!   least every hᵢ and every hᵢ + hⱼ, hᵢ = ⌈Tᵢ/2⌉ + Jᵢ + Jₛ referenced to the
//!   slowest input s, and its release is then periodic in Tₛ with the
//!   stamp-level jitter Jₛ + W.

// RFC-0154 D8 layer L-b (#6653), over C1's arithmetic (#6648).

use nros_orchestration_ir::evidence::Evidence;
use nros_rt_ir::merge::{
    Absent, Clock, EventModel, Fact, MergeRule, Premised, Released, SyncPolicy, release_model,
    window_bound,
};
use proptest::prelude::*;

const D: Evidence = Evidence::Declared;

/// Times up to 2³² µs (about 71 minutes), which no sum of five overflows.
fn time() -> impl Strategy<Value = u64> {
    0_u64..=(1 << 32)
}

/// A period, at least 1 µs.
fn period() -> impl Strategy<Value = u64> {
    1_u64..=(1 << 32)
}

fn fact(name: &'static str, field: &'static str) -> impl Strategy<Value = Fact> {
    prop_oneof![
        time().prop_map(|us| Fact::Known(Premised::new(us, D))),
        Just(Fact::Absent(Absent::on(name, field, "a bound"))),
    ]
}

/// Any input: periodic, or sporadic with each fact known or absent.
fn input() -> impl Strategy<Value = EventModel> {
    prop_oneof![
        (period(), time()).prop_map(|(t, j)| EventModel::periodic(
            "/in",
            Premised::new(t, D),
            Premised::new(j, D)
        )),
        (fact("/in", "max_rate"), fact("/in", "min_rate"))
            .prop_map(|(d, g)| EventModel::sporadic("/in", d, g)),
    ]
}

/// Any rule.
fn rule() -> impl Strategy<Value = MergeRule> {
    let clock = prop_oneof![Just(Clock::Same), Just(Clock::Different)];
    prop_oneof![
        Just(MergeRule::Sum),
        time().prop_map(|timeout_us| MergeRule::TimeoutAny { timeout_us }),
        clock.clone().prop_map(|clock| MergeRule::SyncMin {
            policy: SyncPolicy::Exact,
            clock
        }),
        (time(), proptest::option::of(time()), clock).prop_map(|(window_us, emit, clock)| {
            MergeRule::SyncMin {
                policy: SyncPolicy::Approximate {
                    window_us,
                    emit_us: emit.map(|us| Premised::new(us, D)),
                },
                clock,
            }
        }),
    ]
}

/// hᵢ for every input but the slowest (the first of equals), recomputed from
/// the rule's statement rather than through `window_bound`.
fn reaches(inputs: &[(u64, u64)]) -> Vec<u64> {
    let t_max = inputs.iter().map(|i| i.0).max().expect("inputs");
    let s = inputs
        .iter()
        .position(|i| i.0 == t_max)
        .expect("the slowest");
    let j_s = inputs[s].1;
    inputs
        .iter()
        .enumerate()
        .filter(|&(k, _)| k != s)
        .map(|(_, &(t, j))| t.div_ceil(2) + j + j_s)
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2_000))]

    /// Every rule over every input shape gives a model or a non-empty list of
    /// what is missing; nothing panics.
    #[test]
    fn the_release_is_total(rule in rule(), inputs in proptest::collection::vec(input(), 0..=5)) {
        match release_model(&rule, &inputs) {
            Released::Model { load, .. } => prop_assert_eq!(load.len(), inputs.len()),
            Released::Missing { facts } => prop_assert!(!facts.is_empty()),
            Released::Refused { refusals } => prop_assert!(!refusals.is_empty()),
        }
        if inputs.is_empty() {
            let missing = matches!(release_model(&rule, &inputs), Released::Missing { .. });
            prop_assert!(missing, "no input releases nothing");
        }
    }

    /// Raising one periodic input's jitter never gives a tighter release.
    #[test]
    fn the_release_is_monotone_in_jitter(
        rule in rule(),
        inputs in proptest::collection::vec((period(), time()), 1..=5),
        k in any::<prop::sample::Index>(),
        more in time(),
    ) {
        let model = |xs: &[(u64, u64)]| -> Vec<EventModel> {
            xs.iter()
                .map(|&(t, j)| EventModel::periodic("/in", Premised::new(t, D), Premised::new(j, D)))
                .collect()
        };
        let before = release_model(&rule, &model(&inputs));
        let mut raised = inputs.clone();
        let at = k.index(raised.len());
        raised[at].1 += more;
        let after = release_model(&rule, &model(&raised));
        prop_assert!(before.leq(&after), "{:?} then {:?}", before, after);
    }

    /// M4 over two to five periodic inputs: the bound is the larger of every
    /// reach and every pair of reaches, `approximate` matches exactly when the
    /// window meets it, and the match is periodic in the slowest period with
    /// jitter Jₛ + W.
    #[test]
    fn approximate_matches_exactly_at_or_above_every_reach_and_pair(
        inputs in proptest::collection::vec((period(), time()), 2..=5),
        window_us in 0_u64..=(1 << 35),
        clock in prop_oneof![Just(Clock::Same), Just(Clock::Different)],
    ) {
        let h = reaches(&inputs);
        let mut want = h.iter().copied().max().unwrap_or(0);
        for a in 0..h.len() {
            for b in a + 1..h.len() {
                want = want.max(h[a] + h[b]);
            }
        }
        let (s, need) = window_bound(&inputs).expect("inputs");
        prop_assert_eq!(need, want);
        let models: Vec<EventModel> = inputs
            .iter()
            .map(|&(t, j)| EventModel::periodic("/in", Premised::new(t, D), Premised::new(j, D)))
            .collect();
        let rule = MergeRule::SyncMin {
            policy: SyncPolicy::Approximate { window_us, emit_us: None },
            clock,
        };
        match release_model(&rule, &models) {
            Released::Model { release, .. } => {
                prop_assert!(window_us >= need);
                prop_assert_eq!(release.period_us.map(|p| p.us), Some(inputs[s].0));
                prop_assert_eq!(release.jitter_us.map(|p| p.us), Some(inputs[s].1 + window_us));
            }
            Released::Missing { facts } => {
                prop_assert!(window_us < need);
                let window = format!("at least {need} µs (it is {window_us} µs)");
                prop_assert!(facts.iter().any(|f| f.field.contains(&window)), "{:?}", facts);
                prop_assert_eq!(
                    facts.iter().any(|f| f.field.contains("clocks")),
                    clock == Clock::Different
                );
            }
            Released::Refused { refusals } => {
                prop_assert!(false, "periodic inputs are never refused: {:?}", refusals);
            }
        }
    }
}
