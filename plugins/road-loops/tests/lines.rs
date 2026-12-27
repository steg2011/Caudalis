//! Spec 045, AC6: what the simulated unit says is what the driver reads, whatever happens to the line.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use caudalis_loop_controller::{Traffic, Unit};
use caudalis_road_loops::Reader;
use proptest::prelude::*;

const SECOND: Duration = Duration::from_secs(1);

fn unit() -> Unit {
    let mut unit = Unit::new(3);
    unit.set_traffic(Traffic {
        per_hour: 3_600,
        speed_kmh: 97,
        occupancy_permille: 45,
    });
    unit.set_failed(3, true);
    unit
}

#[test]
fn reads_what_the_unit_says() {
    let mut unit = unit();
    let mut reader = Reader::new("d1", 3);
    let lanes = reader.read(&unit.cycle(SECOND));
    let lanes: Vec<_> = lanes
        .iter()
        .map(|one| {
            (
                one.lane,
                one.cycle_ms,
                one.vehicles,
                one.speed_kmh,
                one.occupancy_permille,
                one.healthy,
            )
        })
        .collect();
    let expected = [
        (1, 1_000, 1, 97, 45, true),
        (2, 1_000, 1, 97, 45, true),
        (3, 1_000, 0, 0, 0, false),
    ];
    assert_eq!(lanes, expected);
    // A unit with more lanes than the station has.
    assert_eq!(Reader::new("d1", 2).read(&unit.cycle(SECOND)).len(), 2);
}

proptest! {
    /// Whatever is lost or changed, what is read is what was said.
    #[test]
    fn a_damaged_line_is_dropped(
        pieces in prop::collection::vec(1_usize..40, 1..20),
        damage in prop::collection::vec((0_usize..400, prop::option::of(any::<u8>())), 0..4),
    ) {
        let mut unit = unit();
        let clean: Vec<u8> = (0..4).flat_map(|_| unit.cycle(SECOND)).collect();
        let said = Reader::new("d1", 3).read(&clean);
        prop_assert_eq!(said.len(), 12);
        let mut line = clean;
        for (at, byte) in &damage {
            if *at < line.len() {
                match byte {
                    Some(byte) => line[*at] = *byte,
                    None => _ = line.remove(*at),
                }
            }
        }
        let mut reader = Reader::new("d1", 3);
        let (mut read, mut rest) = (Vec::new(), line.as_slice());
        for piece in pieces.iter().cycle() {
            if rest.is_empty() {
                break;
            }
            let (now, later) = rest.split_at((*piece).min(rest.len()));
            read.extend(reader.read(now));
            rest = later;
        }
        // One damaged byte spoils two lines at most, if it was the end of one.
        prop_assert!(read.len() + 2 * damage.len() >= 12, "{} read", read.len());
        for one in &read {
            prop_assert!(said.contains(one), "{one:?}");
        }
    }
}
