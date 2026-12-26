use caudalis_ntcip_controller::{Colours, Model};

use crate::station::*;

fn sign() -> Station {
    Station::new(VMS, Colours::Classic)
}

/// The first and last row and column with something lit, from 0.
fn bounds(station: &Station) -> (usize, usize, usize, usize) {
    let face = station.face();
    let width = usize::from(face.columns);
    let lit: Vec<_> = (0..face.pixels.len())
        .filter(|at| face.pixels[*at] != 0)
        .collect();
    let rows = lit.iter().map(|at| at / width);
    let columns = lit.iter().map(|at| at % width);
    (
        rows.clone().min().unwrap(),
        rows.max().unwrap(),
        columns.clone().min().unwrap(),
        columns.max().unwrap(),
    )
}

#[test]
fn a_letter_on_a_sign_for_one() {
    let model = Model::Vms {
        lines: 1,
        columns: 1,
    };
    let mut station = Station::new(model, Colours::Classic);
    assert_eq!(station.show("F"), 0);
    let expected = "|F|\nAAAAA\nA....\nA....\nAAAA.\nA....\nA....\nA....";
    assert_eq!(station.face().to_string(), expected);
    let mut white = Station::new(
        Model::Vss {
            rows: 7,
            columns: 5,
        },
        Colours::One,
    );
    assert_eq!(white.show("F"), 0);
    assert_eq!(white.face().to_string(), expected.replace('A', "W"));
}

#[test]
fn a_full_sign() {
    let mut station = sign();
    assert_eq!(station.show("[jl2]HHHHHHHHHHHHHHHHHH[nl]H[nl]H"), 0);
    assert_eq!(bounds(&station), (0, 24, 0, 106));
    assert_eq!(station.lines(), ["HHHHHHHHHHHHHHHHHH", "H", "H"]);
    // One character and one line too many.
    assert_eq!(station.define(4, 2, "HHHHHHHHHHHHHHHHHHH", 1), 5);
    assert_eq!(station.syntax(), (5, 18));
    assert_eq!(station.define(4, 2, "H[nl]H[nl]H[nl]H", 1), 5);
    assert_eq!(station.syntax(), (5, 11));
}

#[test]
fn text_at_every_side() {
    // An H has 5 by 7 pixels, so 102 columns and 18 rows are left.
    for (multi, expected) in [
        ("H", (9, 15, 51, 55)),
        ("[jl2][jp2]H", (0, 6, 0, 4)),
        ("[jp4][jl4]H", (18, 24, 102, 106)),
        // The odd row is below, and the odd column after the text.
        ("H[nl4]H", (3, 20, 51, 55)),
        ("HH", (9, 15, 48, 58)),
        ("H[sc4]H[/sc]H", (9, 15, 43, 62)),
        ("[tr11,3,20,8][jl4][jp4]H", (3, 9, 25, 29)),
        ("[tr101,18,0,0][jl2][jp2]H", (17, 23, 100, 104)),
    ] {
        let mut station = sign();
        assert_eq!(station.show(multi), 0, "{multi}");
        assert_eq!(bounds(&station), expected, "{multi}");
    }
}

#[test]
fn several_justifications() {
    let mut station = sign();
    assert_eq!(station.show("[jl2]LFT[jl3]CNTR[jl4]RIGHT"), 0);
    assert_eq!(station.lines(), ["LFT CNTR RIGHT"]);
    assert_eq!(bounds(&station), (9, 15, 0, 106));
    assert_eq!(station.show("[jp2]TOP[nl][jp3]MIDDLE[nl][jp4]BOTTOM"), 0);
    assert_eq!(station.lines(), ["TOP", "MIDDLE", "BOTTOM"]);
}

#[test]
fn colours() {
    let mut station = sign();
    let colours = |station: &Station| {
        let mut found = station.face().pixels;
        found.sort_unstable();
        found.dedup();
        found
    };
    assert_eq!(station.show("[pb3][cf1]A[cf]B"), 0);
    assert_eq!(colours(&station), [1, 3, 9]);
    assert_eq!(station.show("A[cb5]"), 0);
    assert_eq!(colours(&station), [5, 9]);
    assert_eq!(station.show("[cr1,1,2,0,6]"), 0);
    assert_eq!(bounds(&station), (0, 24, 0, 1));
    assert!(station.lines().is_empty());

    let mut full = Station::new(VMS, Colours::Full);
    assert_eq!(full.show("[cf250,5,5]A[cf4]B"), 0);
    assert_eq!(colours(&full), [0, 1, 4]);
    let mut one = Station::new(VMS, Colours::One);
    assert_eq!(one.show("[pb1][cf0]A"), 0);
    assert_eq!(colours(&one), [0, 9]);
    assert_eq!(one.define(4, 2, "[cf2]A", 1), 5);
    assert_eq!(one.syntax(), (4, 0));
}

#[test]
fn pages_turn() {
    let mut station = sign();
    assert_eq!(station.show("[pt20o5]ONE[np]TWO[np][pt10o0]THREE"), 0);
    let mut seen = Vec::new();
    for _ in 0..13 {
        seen.push(station.lines().concat());
        station.millis += 500;
    }
    let round = [
        "ONE", "ONE", "ONE", "ONE", "", "TWO", "TWO", "TWO", "TWO", "", "THREE", "THREE", "ONE",
    ];
    assert_eq!(seen, round);
    // A single page does not go away.
    assert_eq!(station.show("[pt1o50]ONE"), 0);
    station.wait(3);
    assert_eq!(station.lines(), ["ONE"]);
    let pages = "[np]".repeat(6);
    assert_eq!(station.define(4, 2, &pages, 1), 5);
    assert_eq!((station.number("4.15.0"), station.syntax()), (6, (12, 20)));
}

#[test]
fn flashing() {
    let mut station = sign();
    assert_eq!(station.show("STAY [fl]GO[/fl]"), 0);
    let seen = |station: &mut Station| {
        let lines = station.lines();
        station.millis += 500;
        lines.concat()
    };
    assert_eq!(
        [seen(&mut station), seen(&mut station), seen(&mut station)],
        ["STAY GO", "STAY ", "STAY GO"]
    );
    assert_eq!(station.show("[flo10t5]GO"), 0);
    let seen: Vec<_> = (0..4).map(|_| seen(&mut station)).collect();
    assert_eq!(seen, ["", "", "GO", ""]);
    assert_eq!(station.show("[flt0o5]GO"), 0);
    station.millis += 300;
    assert_eq!(station.lines(), ["GO"]);
    // Nothing may cover it.
    assert_eq!(station.define(4, 2, "[fl]A[/fl][tr1,1,0,0]B", 1), 5);
    assert_eq!(station.syntax(), (11, 21));
}

#[test]
fn characters_and_capitals() {
    let mut station = sign();
    assert_eq!(station.show("[JL2]a[[b]][hc41][HC7e][fo1][FO]"), 0);
    assert_eq!(station.lines(), ["a[b]A~"]);
}

#[test]
fn mistakes_and_where_they_are() {
    let mut station = sign();
    for (multi, expected) in [
        ("AB[xy]", (3, 2)),
        ("AB[", (3, 2)),
        ("AB]", (3, 2)),
        ("[]", (3, 0)),
        ("[f1]", (3, 0)),
        ("[mvtdw,1,1,A]", (3, 0)),
        ("[ms1,1]A[/ms1,1]", (3, 0)),
        ("[jl5]A", (4, 0)),
        ("[jl6]A", (4, 0)),
        ("A[jl2]B", (11, 1)),
        ("[jp1]A", (4, 0)),
        ("A[jp4]", (11, 1)),
        ("[jp4]A[nl][jp2]B", (11, 10)),
        ("[cf10]A", (4, 0)),
        ("[cf1,2,3]A", (4, 0)),
        ("A[pb1]", (11, 1)),
        ("[fo2]", (6, 0)),
        ("[fo0]", (4, 0)),
        ("[fo1,0000]", (13, 0)),
        ("[fo1,xyz]", (4, 0)),
        ("A\u{7f}", (7, 1)),
        ("[hc80]", (7, 0)),
        ("[hc]", (4, 0)),
        ("[hc0]", (4, 0)),
        ("[pt0o5]", (4, 0)),
        ("[pt256]", (4, 0)),
        ("[flt100]", (4, 0)),
        ("[flt1t2]", (4, 0)),
        ("[sc]", (4, 0)),
        ("[sc100]", (4, 0)),
        ("[nlx]", (4, 0)),
        ("[g9]", (15, 0)),
        ("[g0]", (4, 0)),
        ("[g]", (4, 0)),
        ("[tr1,1,108,1]", (4, 0)),
        ("[tr0,1,1,1]", (4, 0)),
        ("[tr1,1,4,7]A", (5, 11)),
        ("[tr1,1,5,6]A", (5, 0)),
        ("[cr1,1,1,1]", (4, 0)),
        ("[cr1,26,1,1,1]", (4, 0)),
        ("[jl2]AAAAAAAAAA[jl4]AAAAAAAAAA", (5, 20)),
    ] {
        assert_eq!(station.define(4, 1, multi, 1), 5, "{multi}");
        assert_eq!(station.syntax(), expected, "{multi}");
        assert_eq!(station.number("5.9.0"), 5);
    }
    let font = station.number("3.2.1.7.1");
    assert_eq!(station.define(4, 1, &format!("[fo1,{font:04X}]A"), 1), 4);
}
