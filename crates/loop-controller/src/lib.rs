//! A simulated unit that counts vehicles over road loops (spec 045), as the XL-1000 series of Excel Technology does. The maker
//! has not published any of the formats of that one, so the lines here are our own:
//!
//! ```text
//! $LANE,2,1000,1,97,45,OK*9B1C
//! ```
//!
//! That is the lane, the length of the cycle in milliseconds, the vehicles, their mean speed in km/h, the occupancy in
//! thousandths, and whether the loops work. After the star comes the CRC-16/CCITT-FALSE of everything between `$` and `*`, and then CR
//! and LF.

use std::time::Duration;

/// What drives over the loops of one lane.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Traffic {
    /// Vehicles in an hour.
    pub per_hour: u32,
    /// How fast they are.
    pub speed_kmh: u32,
    /// How much of the time one stands over a loop, in thousandths.
    pub occupancy_permille: u32,
}

#[derive(Clone, Copy, Debug, Default)]
struct Lane {
    traffic: Traffic,
    /// The part of the next vehicle that has gone by, in vehicles per hour times milliseconds.
    waiting: u64,
    failed: bool,
}

/// A unit with the loops of one station.
#[derive(Clone, Debug)]
pub struct Unit {
    lanes: Vec<Lane>,
}

const HOUR_MS: u64 = 3_600_000;

impl Unit {
    /// Has so many lanes, and no traffic yet.
    pub fn new(lanes: usize) -> Self {
        Self {
            lanes: vec![Lane::default(); lanes],
        }
    }

    /// How many lanes it has.
    pub fn lanes(&self) -> usize {
        self.lanes.len()
    }

    /// The same traffic in each lane from now on.
    pub fn set_traffic(&mut self, traffic: Traffic) {
        for lane in &mut self.lanes {
            lane.traffic = traffic;
        }
    }

    /// The loops of this lane break, or work again. The first is 1.
    pub fn set_failed(&mut self, lane: usize, failed: bool) {
        let lane = lane.checked_sub(1).and_then(|at| self.lanes.get_mut(at));
        if let Some(lane) = lane {
            lane.failed = failed;
        }
    }

    /// What it says after a cycle: one line for each lane.
    pub fn cycle(&mut self, length: Duration) -> Vec<u8> {
        let ms = u64::try_from(length.as_millis()).unwrap_or(HOUR_MS);
        let mut said = String::new();
        for (number, lane) in (1..).zip(&mut self.lanes) {
            lane.waiting += u64::from(lane.traffic.per_hour) * ms;
            let vehicles = lane.waiting / HOUR_MS;
            lane.waiting %= HOUR_MS;
            let speed = if vehicles > 0 {
                lane.traffic.speed_kmh
            } else {
                0
            };
            let (vehicles, speed, occupancy, state) = match lane.failed {
                true => (0, 0, 0, "FAIL"),
                false => (vehicles, speed, lane.traffic.occupancy_permille, "OK"),
            };
            let line = format!("LANE,{number},{ms},{vehicles},{speed},{occupancy},{state}");
            let crc = crc(line.as_bytes());
            said.push_str(&format!("${line}*{crc:04X}\r\n"));
        }
        said.into_bytes()
    }
}

/// CRC-16/CCITT-FALSE.
fn crc(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0xFFFF, |crc, byte| {
        (0..8).fold(crc ^ (u16::from(*byte) << 8), |crc, _| match crc & 0x8000 {
            0 => crc << 1,
            _ => (crc << 1) ^ 0x1021,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checksum_is_the_known_one() {
        assert_eq!(crc(b"123456789"), 0x29B1);
    }

    #[test]
    fn counts_every_vehicle_once() {
        let mut unit = Unit::new(1);
        unit.set_traffic(Traffic {
            per_hour: 1_000,
            speed_kmh: 90,
            occupancy_permille: 50,
        });
        let mut vehicles = 0;
        for _ in 0..3_600 {
            let line = String::from_utf8_lossy(&unit.cycle(Duration::from_secs(1))).into_owned();
            let word = line.split(',').nth(3).map(str::parse::<u32>);
            vehicles += word.and_then(Result::ok).unwrap_or(0);
        }
        assert_eq!(vehicles, 1_000);
    }
}
