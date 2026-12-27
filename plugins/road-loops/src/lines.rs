use caudalis_proto::plugin::LaneMeasurement;

/// No line is longer.
const LONGEST: usize = 120;
const LONGEST_CYCLE_MS: u32 = 60_000;

/// Reads the lines of one unit, in whatever pieces they come. What is damaged is dropped.
#[derive(Clone, Debug)]
pub struct Reader {
    station: String,
    lanes: u32,
    /// The line so far, from its `$`. `None` between two lines.
    line: Option<Vec<u8>>,
}

impl Reader {
    /// For the unit of this station.
    pub fn new(station: &str, lanes: u32) -> Self {
        Self {
            station: station.to_owned(),
            lanes,
            line: None,
        }
    }

    /// Takes what has come, and returns what it says of the lanes.
    pub fn read(&mut self, bytes: &[u8]) -> Vec<LaneMeasurement> {
        let mut found = Vec::new();
        for byte in bytes {
            match (byte, &mut self.line) {
                (b'$', line) => *line = Some(Vec::new()),
                (b'\n', line) => {
                    let line = line.take();
                    found.extend(line.and_then(|line| self.lane(&line)));
                }
                (byte, Some(line)) if line.len() < LONGEST => line.push(*byte),
                (_, line) => *line = None,
            }
        }
        found
    }

    /// Reads one line without its `$` and its line feed.
    fn lane(&self, line: &[u8]) -> Option<LaneMeasurement> {
        let line = std::str::from_utf8(line).ok()?.strip_suffix('\r')?;
        let (said, sum) = line.rsplit_once('*')?;
        if sum != format!("{:04X}", crc(said.as_bytes())) {
            return None;
        }
        let words: Vec<_> = said.split(',').collect();
        let ["LANE", lane, cycle, vehicles, speed, occupancy, state] = words.as_slice() else {
            return None;
        };
        let healthy = match *state {
            "OK" => true,
            "FAIL" => false,
            _ => return None,
        };
        let one = LaneMeasurement {
            station_id: self.station.clone(),
            lane: lane.parse().ok()?,
            cycle_ms: cycle.parse().ok()?,
            vehicles: vehicles.parse().ok()?,
            speed_kmh: speed.parse().ok()?,
            occupancy_permille: occupancy.parse().ok()?,
            healthy,
        };
        let fits = (1..=self.lanes).contains(&one.lane)
            && (1..=LONGEST_CYCLE_MS).contains(&one.cycle_ms)
            && one.occupancy_permille <= 1_000;
        fits.then_some(one)
    }
}

/// CRC-16/CCITT-FALSE.
fn crc(bytes: &[u8]) -> u16 {
    let mut crc = 0xFFFF_u16;
    for byte in bytes {
        crc ^= u16::from(*byte) << 8;
        for _ in 0..8 {
            let over = crc & 0x8000 != 0;
            crc <<= 1;
            if over {
                crc ^= 0x1021;
            }
        }
    }
    crc
}
