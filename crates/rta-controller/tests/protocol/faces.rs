use caudalis_rta_controller::{Annulus, Lanterns, Model};

use crate::master::*;

#[test]
fn text_fills_the_lines_from_the_top_left() {
    let mut master = Master::new(&[VMS]);
    assert_eq!(master.lines(1), ["      "; 3]);
    let text = b"ROAD  CLOSED";
    let header = [0x0A, 1, 1, 0, 0, 0b011, 12];
    master.done(&sealed(&[&header[..], text].concat()));
    assert!(master.blank(1));
    master.done(&[0x0E, 1, 1]);
    let face = master.controller.face(1, master.now).unwrap();
    assert_eq!((face.rows, face.columns), (3, 6));
    assert_eq!(face.lines, ["ROAD  ", "CLOSED", "      "]);
    assert!(face.pixels.is_empty() && !face.blank());
    assert_eq!(face.lanterns, Lanterns::WigWag);
    let drawn = "|ROAD  |\n|CLOSED|\n|      |\nannulus Off, lanterns WigWag";
    assert_eq!(face.to_string(), drawn);
    assert!(master.controller.face(0, master.now).is_none());
    assert!(master.controller.face(2, master.now).is_none());
}

#[test]
fn pixels_in_colour() {
    let mut master = Master::new(&[LUMS]);
    // The first pixel is in the lower half of the first byte.
    let bits = [0x21, 0x03, 0, 0, 0, 0x90];
    master.done(&graphics(1, (4, 3), 0x0D, 0b10000, &bits));
    master.done(&[0x0E, 1, 1]);
    let face = master.controller.face(1, master.now).unwrap();
    assert_eq!(face.pixels, [1, 2, 3, 0, 0, 0, 0, 0, 0, 0, 0, 9]);
    assert_eq!((face.annulus, face.lines.len()), (Annulus::On, 0));
    let drawn = "RYG\n...\n...\n..A\nannulus On, lanterns Off";
    assert_eq!(face.to_string(), drawn);
}

#[test]
fn pixels_in_one_colour() {
    let mut master = Master::new(&[VSS]);
    let bits = [0b0000_0001, 0b1000_0000, 0b10];
    master.done(&high(1, (3, 6), 0, 0b01000, &bits));
    master.done(&[0x0E, 1, 1]);
    let face = master.controller.face(1, master.now).unwrap();
    let mut pixels = [0; 18];
    for lit in [0, 15, 17] {
        pixels[lit] = 7;
    }
    assert_eq!(face.pixels, pixels);
    assert_eq!(face.annulus, Annulus::Flashing);
}

/// A red ring and numerals on top of it, then nothing in the transition.
#[test]
fn frames_on_top_of_each_other() {
    let mut master = Master::new(&[LUMS]);
    master.done(&graphics(1, (4, 3), 1, 0b10000, &[0b0000_0111, 0]));
    master.done(&graphics(2, (4, 3), 0, 0, &[0b0001_0010, 0]));
    master.done(&[0x0C, 1, 1, 100, 1, 0, 2, 5, 0]);
    master.done(&[0x0F, 1, 1]);
    let face = master.controller.face(1, master.now).unwrap();
    assert_eq!(face.pixels, [1, 7, 1, 0, 7, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(face.annulus, Annulus::On);
    assert_eq!(master.showing(1), (2, 1, 0));
    master.wait(500);
    assert!(master.blank(1));
    assert_eq!(master.showing(1), (0, 1, 0));
    master.wait(1_000);
    assert!(!master.blank(1));
}

/// Graphics signs have text frames too (3.6.3.29): characters of 7 by 5 pixels, 2 apart.
#[test]
fn text_on_a_graphics_sign() {
    let sign = Model::Vss {
        rows: 16,
        columns: 12,
    };
    let mut master = Master::new(&[sign]);
    master.text(1, "L IT");
    master.done(&[0x0E, 1, 1]);
    let face = master.controller.face(1, master.now).unwrap();
    let drawn = face.to_string();
    let rows: Vec<_> = drawn.lines().collect();
    assert_eq!(rows[0], "W...........");
    assert_eq!(rows[6], "WWWWW.......");
    assert_eq!(rows[9], ".WWW...WWWWW");
    assert_eq!(rows[15], ".WWW.....W..");
    let five = sealed(&[0x0A, 2, 1, 0, 0, 0, 5, b'1', b'2', b'3', b'4', b'5']);
    master.refused(&five, 6);
}
