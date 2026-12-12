use super::*;

fn noop(_: &Ir, _: &Results, _: &mut Vec<Finding>) -> Box<dyn Any> {
    Box::new(())
}

const fn pass(name: &'static str, level: Level, needs: &'static [&'static str]) -> Pass {
    Pass {
        name,
        level,
        needs,
        run: noop,
    }
}

fn names(passes: &[Pass]) -> Vec<&'static str> {
    order(passes)
        .expect("an order")
        .into_iter()
        .map(|i| passes[i].name)
        .collect()
}

#[test]
fn the_registry_is_well_formed() {
    order(registry()).expect("the compiler's passes have an order");
}

#[test]
fn a_pass_runs_after_what_it_needs_and_levels_run_in_order() {
    let passes = [
        pass("why", Level::Realized, &["rta"]),
        pass("rta", Level::Realized, &[]),
        pass("backlog", Level::Timing, &[]),
        pass("levels", Level::Dispatch, &["backlog"]),
    ];
    assert_eq!(names(&passes), ["backlog", "levels", "rta", "why"]);
}

#[test]
fn a_badly_formed_set_is_refused_with_its_reason() {
    assert_eq!(
        order(&[
            pass("a", Level::Timing, &[]),
            pass("a", Level::Realized, &[])
        ]),
        Err(OrderError::Duplicate("a"))
    );
    assert_eq!(
        order(&[pass("a", Level::Timing, &["b"])]),
        Err(OrderError::UnknownNeed {
            pass: "a",
            need: "b"
        })
    );
    assert_eq!(
        order(&[
            pass("a", Level::Timing, &["b"]),
            pass("b", Level::Realized, &[])
        ]),
        Err(OrderError::NeedsLowerLevel {
            pass: "a",
            need: "b"
        })
    );
    assert_eq!(
        order(&[
            pass("a", Level::Timing, &["b"]),
            pass("b", Level::Timing, &["a"])
        ]),
        Err(OrderError::Cycle(vec!["a", "b"]))
    );
}

#[test]
fn a_pass_on_a_level_not_built_does_not_run_nor_does_what_needs_it() {
    fn count(_: &Ir, r: &Results, _: &mut Vec<Finding>) -> Box<dyn Any> {
        Box::new(r.names().count())
    }
    let passes = [
        Pass {
            name: "rta",
            level: Level::Realized,
            needs: &[],
            run: count,
        },
        Pass {
            name: "why",
            level: Level::Realized,
            needs: &["rta"],
            run: count,
        },
        Pass {
            name: "backlog",
            level: Level::Timing,
            needs: &[],
            run: count,
        },
    ];
    let ir = Ir::new(false, Tir::default(), Some(Dir::default()), None);
    let (results, _) = run(&passes, &ir).expect("an order");
    assert_eq!(results.names().collect::<Vec<_>>(), ["backlog"]);
    // A later pass reads an earlier one's result by name and type.
    let ir = Ir::new(
        false,
        Tir::default(),
        Some(Dir::default()),
        Some(Rir::default()),
    );
    let (results, _) = run(&passes, &ir).expect("an order");
    assert_eq!(results.get::<usize>("why"), Some(&2));
    assert_eq!(results.get::<String>("why"), None);
}
