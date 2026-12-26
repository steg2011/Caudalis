use crate::master::*;

const MINUTE: u64 = 60_000;

/// A master with frames 1 to 4, message 1 and a Monday, five minutes to eight.
fn monday() -> Master {
    let mut master = Master::new(&[VMS, VMS]);
    for (id, text) in [(1, "ONE"), (2, "TWO"), (3, "THREE"), (4, "FOUR")] {
        master.text(id, text);
    }
    // Frame 1 and frame 2 for a second each, half a second apart.
    master.done(&[0x0C, 1, 7, 50, 1, 10, 2, 10, 0]);
    master.done(&[0x09, 28, 12, 0x07, 0xEA, 7, 55, 0]);
    master
}

/// Lets time pass without losing the session.
fn pass(master: &mut Master, minutes: u64) {
    for _ in 0..minutes {
        master.wait(MINUTE);
        master.ask(&[0x05]);
    }
}

#[test]
fn a_plan_runs_by_the_clock() {
    let mut master = monday();
    // On Mondays frame 3 from 8:00 to 8:10, message 1 to 8:20, and blank to 8:30.
    let plan = [
        0x0D, 5, 9, 2, 1, 3, 8, 0, 8, 10, 2, 1, 8, 10, 8, 20, 1, 0, 8, 20, 8, 30, 0,
    ];
    master.done(&plan);
    assert_eq!(master.ask(&[0x17, 2, 5]), plan);
    master.done(&[0x10, 1, 5]);
    assert_eq!(master.ask(&[0x12]), [0x13, 1, 1, 5]);
    assert_eq!(master.showing(1), (0, 0, 0));
    pass(&mut master, 5);
    assert_eq!(master.status().1[0], [1, 0, 1, 3, 103, 0, 0, 5, 9]);
    assert!(master.blank(2), "the plan is for sign 1");
    pass(&mut master, 10);
    assert_eq!(master.status().1[0], [1, 0, 1, 1, 101, 1, 7, 5, 9]);
    master.wait(1_200);
    assert_eq!(master.showing(1), (0, 1, 5), "a transition");
    master.wait(400);
    assert_eq!(master.lines(1)[0], "TWO   ");
    pass(&mut master, 10);
    assert_eq!(master.showing(1), (0, 0, 5));
    assert!(master.blank(1));
    pass(&mut master, 10);
    assert_eq!(master.showing(1), (0, 0, 0));
}

#[test]
fn an_order_overrides_a_plan() {
    let mut master = monday();
    master.done(&[0x0D, 5, 9, 0x7F, 1, 3, 0, 0, 0, 0, 0]);
    master.done(&[0x10, 1, 5]);
    assert_eq!(master.showing(1), (3, 0, 5));
    master.done(&[0x0E, 1, 4]);
    assert_eq!(master.showing(1), (4, 0, 0));
    // It is still the active plan, to which frame 0 goes back.
    master.refused(&[0x11, 1, 5], 0x0F);
    let frame = sealed(&[0x0A, 3, 2, 0, 0, 0, 1, b'X']);
    master.refused(&frame, 0x0F);
    master.done(&[0x0E, 1, 0]);
    assert_eq!(master.lines(1)[0], "THREE ");
    // Message 0 waits until the message has completed.
    master.done(&[0x0F, 1, 1]);
    master.wait(200);
    master.done(&[0x0F, 1, 0]);
    assert_eq!(master.showing(1), (1, 1, 0));
    master.wait(1_400);
    master.done(&[0x0F, 1, 0]);
    assert_eq!(master.showing(1), (2, 1, 0));
    master.wait(899);
    assert_eq!(master.lines(1)[0], "TWO   ");
    master.wait(1);
    assert_eq!(master.lines(1)[0], "THREE ");
    assert_eq!(master.showing(1), (3, 0, 5));
}

#[test]
fn enabling_and_disabling() {
    let mut master = monday();
    let plan = |id, start, stop| [0x0D, id, 1, 0x7F, 1, 3, start, 0, stop, 0, 0];
    master.done(&plan(1, 8, 9));
    master.done(&plan(2, 9, 10));
    master.done(&plan(3, 7, 8));
    master.done(&plan(4, 8, 20));
    master.done(&[0x10, 1, 1]);
    master.done(&[0x10, 1, 2]);
    master.done(&[0x10, 2, 1]);
    assert_eq!(master.ask(&[0x12]), [0x13, 3, 1, 1, 1, 2, 2, 1]);
    for (wrong, error) in [
        ([0x10, 0, 3], 0x0A),
        ([0x10, 3, 3], 0x0A),
        ([0x10, 1, 9], 0x13),
        ([0x10, 1, 1], 0x15),
        ([0x10, 1, 4], 0x0D),
        ([0x11, 0, 1], 0x0A),
        ([0x11, 1, 9], 0x13),
        ([0x11, 1, 3], 0x14),
    ] {
        master.refused(&wrong, error);
    }
    // A plan that is enabled, and a frame in it, stay as they are.
    master.refused(&plan(1, 8, 9), 0x15);
    master.refused(&sealed(&[0x0A, 3, 2, 0, 0, 0, 1, b'X']), 0x15);
    master.done(&[0x11, 1, 1]);
    assert_eq!(master.ask(&[0x12]), [0x13, 2, 1, 2, 2, 1]);
    // With one that is active, none is disabled.
    master.done(&[0x10, 1, 3]);
    master.refused(&plan(3, 7, 8), 0x0F);
    for code in [0x10, 0x11] {
        master.refused(&[code, 1, 0], 0x0F);
    }
    assert_eq!(master.ask(&[0x12])[1], 3);
    master.done(&[0x11, 2, 0]);
    pass(&mut master, 5);
    master.done(&[0x10, 1, 0]);
    assert_eq!(master.ask(&[0x12]), [0x13, 0]);
    master.done(&plan(1, 8, 9));
}

#[test]
fn plans_that_are_wrong() {
    let mut master = monday();
    for (wrong, error) in [
        (&[0x0D, 1, 1, 0x7F, 0][..], 3),
        (&[0x0D, 1, 1, 0x7F, 1, 1, 0, 0, 1, 0], 3),
        (&[0x0D, 1, 1, 0x7F, 1, 1, 0, 0, 1, 0, 0, 1], 3),
        (&[0x0D, 0, 1, 0x7F, 1, 1, 0, 0, 1, 0, 0], 2),
        (&[0x0D, 1, 1, 0x7F, 1, 9, 0, 0, 1, 0, 0], 0x13),
        (&[0x0D, 1, 1, 0x7F, 2, 9, 0, 0, 1, 0, 0], 0x13),
        (
            &[0x0D, 1, 1, 0x7F, 1, 1, 0, 0, 2, 0, 1, 2, 1, 0, 3, 0, 0],
            0x0D,
        ),
    ] {
        master.refused(wrong, error);
    }
    master.refused(&[0x17, 2, 1], 0x13);
    master.refused(&[0x17, 3, 1], 2);
}
