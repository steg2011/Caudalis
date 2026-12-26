//! The table of graphics (4.3.2, 5.12).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use caudalis_proto::Uptime;

use crate::codes::{graphic as status, scheme};
use crate::crc::checksum;
use crate::model::{Colour, Panel};
use crate::snmp::Status;

/// dmsGraphicBlockNumber goes no further (5.12.7.2).
const MOST_BLOCKS: u32 = 255;
const LONGEST_NAME: usize = 64;

/// A row that is not `notUsed`.
#[derive(Clone, Debug)]
pub struct Graphic {
    pub status: u8,
    pub number: u8,
    pub name: Vec<u8>,
    pub height: u8,
    pub width: u16,
    pub kind: u8,
    pub transparent: bool,
    /// dmsGraphicTransparentColor as it was set: one octet or three.
    pub colour: Vec<u8>,
    /// dmsGraphicID, once it has been worked out.
    pub id: u16,
    /// The blocks up to the last one that was set.
    bitmap: Arc<Vec<u8>>,
    /// When the state `calculatingID` ends.
    due: Uptime,
}

impl Graphic {
    /// A row before anybody has written into it. The document gives no defaults. These are the
    /// lowest values that the objects can have.
    fn empty(index: u8, status: u8) -> Self {
        Self {
            status,
            number: index,
            name: Vec::new(),
            height: 1,
            width: 1,
            kind: scheme::ONE_BIT,
            transparent: false,
            colour: vec![0],
            id: 0,
            bitmap: Arc::default(),
            due: Uptime::default(),
        }
    }

    fn pixels(&self) -> usize {
        usize::from(self.height) * usize::from(self.width)
    }

    /// Octets of the whole bitmap (5.12.7).
    fn size(&self) -> usize {
        match self.kind {
            scheme::ONE_BIT => self.pixels().div_ceil(8),
            scheme::FULL => self.pixels() * 3,
            _ => self.pixels(),
        }
    }

    fn octet(&self, index: usize) -> u8 {
        self.bitmap.get(index).copied().unwrap_or(0)
    }

    /// The transparent colour in the three octets of 5.12.6.7.
    fn three_octets(&self) -> [u8; 3] {
        match (self.kind, &self.colour[..]) {
            (scheme::FULL, &[red, green, blue]) => [red, green, blue],
            (_, &[first, ..]) => [first, 0, 0],
            _ => [0; 3],
        }
    }

    /// dmsGraphicID (5.12.6.7).
    fn identity(&self) -> u16 {
        let [high, low] = self.width.to_be_bytes();
        let [first, second, third] = self.three_octets();
        let header = [
            self.number,
            0,
            self.height,
            high,
            low,
            self.kind,
            self.transparent.into(),
            first,
            second,
            third,
        ];
        let size = self.size();
        // The bits after the last pixel count as zero, whatever was sent.
        let spare = match self.kind {
            scheme::ONE_BIT => size * 8 - self.pixels(),
            _ => 0,
        };
        let bitmap = (0..size).map(|index| {
            let last = index + 1 == size;
            self.octet(index) & if last { 0xFF << spare } else { 0xFF }
        });
        checksum(header.into_iter().chain(bitmap))
    }

    /// The colour of a pixel, or none where whatever is below shows. The bits of a graphic of
    /// one bit take the two colours.
    pub fn pixel(&self, row: u16, column: u16, on: Colour, off: Colour) -> Option<Colour> {
        let index = usize::from(row) * usize::from(self.width) + usize::from(column);
        let (value, colour) = match self.kind {
            scheme::ONE_BIT => {
                let bit = self.octet(index / 8) >> (7 - index % 8) & 1;
                ([bit, 0, 0], if bit == 1 { on } else { off })
            }
            // Reading: the bitmap has blue first (5.12.7), and the transparent colour red
            // (5.12.6.9).
            scheme::FULL => {
                let [blue, green, red] = [0, 1, 2].map(|part| self.octet(index * 3 + part));
                ([red, green, blue], [red, green, blue])
            }
            _ => ([self.octet(index), 0, 0], [self.octet(index), 0, 0]),
        };
        (!self.transparent || value != self.three_octets()).then_some(colour)
    }
}

/// A change of a column that has a value. The status and the bitmap are apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Number,
    Name,
    Height,
    Width,
    Kind,
    Transparent,
    Colour,
}

#[derive(Clone, Debug)]
pub struct Graphics {
    rows: BTreeMap<u8, Graphic>,
    pub entries: u8,
    pub block: u16,
    /// Blocks of each graphic.
    pub blocks: u32,
    panel: Panel,
    busy: Duration,
}

impl Graphics {
    pub fn new(panel: Panel, entries: u8, block: u16, busy: Duration) -> Self {
        let block = block.max(1);
        // Enough for a picture on the whole sign, as far as the numbers of the blocks and the
        // object dmsGraphicMaxSize go. dmsGraphicHeight ends at 255.
        let pixels = u32::from(panel.rows.min(255)) * u32::from(panel.columns);
        let blocks = (pixels * panel.octets() as u32)
            .div_ceil(block.into())
            .min(MOST_BLOCKS)
            .min(u32::from(u16::MAX) / u32::from(block))
            .max(1);
        Self {
            rows: BTreeMap::new(),
            entries,
            block,
            blocks,
            panel,
            busy,
        }
    }

    pub fn largest(&self) -> u32 {
        self.blocks * u32::from(self.block)
    }

    pub fn get(&self, index: u8) -> Graphic {
        self.rows
            .get(&index)
            .cloned()
            .unwrap_or_else(|| Graphic::empty(index, status::NOT_USED))
    }

    /// dmsGraphicNumEntries: those that have been stored to the end.
    pub fn stored(&self) -> u8 {
        let done = |row: &&Graphic| row.status >= status::READY;
        self.rows
            .values()
            .filter(done)
            .count()
            .try_into()
            .unwrap_or(u8::MAX)
    }

    pub fn free(&self) -> u32 {
        let used: usize = self.rows.values().map(|row| row.bitmap.len()).sum();
        (u32::from(self.entries) * self.largest()).saturating_sub(used as u32)
    }

    /// The graphic that MULTI means with a number, if a message can use it now, and its row.
    pub fn numbered(&self, number: u8) -> Option<(u8, &Graphic)> {
        self.rows
            .iter()
            .find(|(_, row)| row.number == number && row.status >= status::READY)
            .map(|(index, row)| (*index, row))
    }

    /// The bitmap in pieces. All blocks exist, and nobody has written into some.
    pub fn block(&self, index: u8, number: u32) -> Vec<u8> {
        let size = usize::from(self.block);
        let start = size * (number.max(1) - 1) as usize;
        let row = self.rows.get(&index);
        (start..start + size)
            .map(|at| row.map_or(0, |row| row.octet(at)))
            .collect()
    }

    fn modifying(&mut self, index: u8) -> Result<&mut Graphic, Status> {
        self.rows
            .get_mut(&index)
            .filter(|row| row.status == status::MODIFYING)
            .ok_or(Status::GenErr)
    }

    pub fn set_block(&mut self, index: u8, number: u32, data: &[u8]) -> Result<(), Status> {
        let size = usize::from(self.block);
        let start = size * (number.max(1) - 1) as usize;
        let bitmap = Arc::make_mut(&mut self.modifying(index)?.bitmap);
        if data.len() > size {
            return Err(Status::BadValue);
        }
        if bitmap.len() < start + size {
            bitmap.resize(start + size, 0);
        }
        let rest = std::iter::repeat(&0);
        for (octet, new) in bitmap
            .iter_mut()
            .skip(start)
            .take(size)
            .zip(data.iter().chain(rest))
        {
            *octet = *new;
        }
        Ok(())
    }

    /// Reading: what 4.3.2 says of a row that is not being modified comes before the range of
    /// the value. Annex C.3.3.8 sets the height of a graphic in use to 0 and expects genErr.
    pub fn set_number(&mut self, index: u8, column: Column, value: i64) -> Result<(), Status> {
        let taken = u8::try_from(value).is_ok_and(|number| self.taken(index, number));
        let panel = self.panel;
        let row = self.modifying(index)?;
        let bad = Status::BadValue;
        let within = |most: u16| {
            let value = u16::try_from(value).map_err(|_| bad)?;
            (1..=most).contains(&value).then_some(value).ok_or(bad)
        };
        match column {
            Column::Number => {
                let number = within(255)? as u8;
                if taken {
                    return Err(bad);
                }
                row.number = number;
            }
            Column::Height => {
                let height = within(panel.rows.min(255))? as u8;
                if row.height != height {
                    row.bitmap = Arc::default();
                }
                row.height = height;
            }
            Column::Width => {
                let width = within(panel.columns)?;
                if row.width != width {
                    row.bitmap = Arc::default();
                }
                row.width = width;
            }
            Column::Kind => {
                // Reading: 5.12.6.6 lists four types and asks for monochrome1bit only. Annex
                // C.3.14.3 uses that and the scheme of the sign. This sign takes no others.
                let kind = within(scheme::FULL.into())? as u8;
                if ![scheme::ONE_BIT, panel.scheme()].contains(&kind) {
                    return Err(bad);
                }
                if row.kind != kind {
                    row.bitmap = Arc::default();
                }
                row.kind = kind;
            }
            Column::Transparent => {
                row.transparent = match value {
                    0 => false,
                    1 => true,
                    _ => return Err(bad),
                };
            }
            Column::Name | Column::Colour => return Err(Status::GenErr),
        }
        Ok(())
    }

    pub fn set_text(&mut self, index: u8, column: Column, value: &[u8]) -> Result<(), Status> {
        let row = self.modifying(index)?;
        match column {
            Column::Name if value.len() <= LONGEST_NAME && value.is_ascii() => {
                row.name = value.to_vec();
            }
            Column::Colour if matches!(value.len(), 1 | 3) => row.colour = value.to_vec(),
            _ => return Err(Status::BadValue),
        }
        Ok(())
    }

    /// Whether another row has this number. Reading: 5.12.6.2 wants it unique. Rows that are not
    /// used do not count, as with fonts (4.3.1.4, D.6), or nobody could choose a number freely.
    fn taken(&self, index: u8, number: u8) -> bool {
        self.rows
            .iter()
            .any(|(other, row)| *other != index && row.number == number)
    }

    /// The state machine of 4.3.2.
    pub fn set_status(&mut self, index: u8, value: i64, now: Uptime) -> Result<(), Status> {
        let state = self.get(index).status;
        match (state, value) {
            // Both with `inUse` and with values that are no requests.
            (status::IN_USE.., _) => return Err(Status::BadValue),
            (_, status::NOT_USED_REQ) => {
                self.rows.remove(&index);
            }
            (status::NOT_USED, status::MODIFY_REQ) => {
                self.rows
                    .insert(index, Graphic::empty(index, status::MODIFYING));
            }
            (status::MODIFYING | status::READY, status::MODIFY_REQ) => {
                if let Some(row) = self.rows.get_mut(&index) {
                    row.status = status::MODIFYING;
                }
            }
            (status::READY, status::READY_REQ) => {}
            (status::MODIFYING, status::READY_REQ) => {
                let row = self.get(index);
                // It got its number when the row was new. As with fonts, 4.3.1.4 c.
                if self.taken(index, row.number) {
                    return Err(Status::BadValue);
                }
                // Reading: the document does not say what happens to a graphic that is larger
                // than dmsGraphicMaxSize, or whose transparent colour is not one of its type.
                let odd = row.transparent && (row.colour.len() == 3) != (row.kind == scheme::FULL);
                if odd || row.size() > self.largest() as usize {
                    return Err(Status::GenErr);
                }
                let due = now + self.busy;
                if let Some(row) = self.rows.get_mut(&index) {
                    row.status = status::CALCULATING;
                    row.due = due;
                }
            }
            _ => return Err(Status::BadValue),
        }
        Ok(())
    }

    /// The next row whose identifier will be ready, and when.
    pub fn next_due(&self) -> Option<(Uptime, u8)> {
        self.rows
            .iter()
            .filter(|(_, row)| row.status == status::CALCULATING)
            .map(|(index, row)| (row.due, *index))
            .min()
    }

    pub fn finish(&mut self, index: u8) {
        if let Some(row) = self.rows.get_mut(&index) {
            row.id = row.identity();
            row.status = status::READY;
        }
    }

    /// Marks those that the message on the sign uses, and frees the others.
    pub fn pin(&mut self, used: &BTreeSet<u8>) {
        for (index, row) in &mut self.rows {
            if row.status >= status::READY {
                row.status = if used.contains(index) {
                    status::IN_USE
                } else {
                    status::READY
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graphic(number: u8, size: (u8, u16), kind: u8, colour: &[u8], bitmap: &[u8]) -> Graphic {
        Graphic {
            number,
            height: size.0,
            width: size.1,
            kind,
            colour: colour.to_vec(),
            bitmap: Arc::new(bitmap.to_vec()),
            ..Graphic::empty(1, status::MODIFYING)
        }
    }

    #[test]
    fn the_identifiers_of_5_12_6_7() {
        let cross = [0x84, 0x92, 0x63, 0x08, 0xC2, 0x48, 0xA1, 0x70];
        let one = graphic(3, (6, 10), scheme::ONE_BIT, &[1], &cross);
        assert_eq!(one.identity(), 0xB95A);
        let two = graphic(4, (6, 10), scheme::ONE_BIT, &[0], &cross);
        assert_eq!(two.identity(), 0xBFF5);
        let letter = [1, 1, 1, 1, 7, 7, 1, 7, 7, 1, 7, 7, 1, 1, 1, 1];
        let mut three = graphic(5, (4, 4), scheme::CLASSIC, &[7], &letter);
        three.transparent = true;
        assert_eq!(three.identity(), 0x8FE0);
        let square = [255, 255, 255, 255, 0, 255, 0, 255, 0, 255, 0, 255];
        let mut four = graphic(7, (2, 2), scheme::FULL, &[0, 255, 0], &square);
        four.transparent = true;
        assert_eq!(four.identity(), 0x078D);
    }

    #[test]
    fn spare_bits_and_blocks_do_not_count() {
        let mut bitmap = vec![0x84, 0x92, 0x63, 0x08, 0xC2, 0x48, 0xA1, 0x7F, 0xAA];
        let one = graphic(3, (6, 10), scheme::ONE_BIT, &[1], &bitmap);
        assert_eq!(one.identity(), 0xB95A);
        // An octet that nobody has sent is zero.
        bitmap.truncate(6);
        let short = graphic(3, (6, 10), scheme::ONE_BIT, &[1], &bitmap);
        bitmap.extend([0, 0]);
        let long = graphic(3, (6, 10), scheme::ONE_BIT, &[1], &bitmap);
        assert_eq!(short.identity(), long.identity());
    }
}
