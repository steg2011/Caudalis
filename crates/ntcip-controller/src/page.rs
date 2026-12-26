//! What a message has become once its tags have been read: things at places, page by page.

use crate::font::{self, HEIGHT, WIDTH};
use crate::graphics::Graphic;
use crate::model::{Colour, Panel};

/// A rectangle of pixels, counted from zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub left: u16,
    pub top: u16,
    pub width: u16,
    pub height: u16,
}

impl Area {
    pub fn overlaps(&self, other: &Self) -> bool {
        self.left < other.left + other.width
            && other.left < self.left + self.width
            && self.top < other.top + other.height
            && other.top < self.top + self.height
    }
}

/// Tenths of a second on and off (6.4.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Flash {
    pub on: u8,
    pub off: u8,
    pub off_first: bool,
}

impl Flash {
    fn lit(self, millis: u64) -> bool {
        let (on, off) = (u64::from(self.on) * 100, u64::from(self.off) * 100);
        let into = millis % (on + off).max(1);
        if self.off_first {
            into >= off
        } else {
            into < on
        }
    }
}

fn lit(flash: Option<Flash>, millis: u64) -> bool {
    flash.is_none_or(|flash| flash.lit(millis))
}

#[derive(Clone, Debug)]
pub enum Thing {
    Rectangle(Colour),
    Character(u8, Colour),
    /// With the colour of its bits that are set, if it has only one.
    Graphic(Graphic, Colour),
}

/// A thing on a page. Later ones lie over earlier ones.
#[derive(Clone, Debug)]
pub struct Item {
    pub thing: Thing,
    pub area: Area,
    pub flash: Option<Flash>,
}

/// The words of a line, for people.
#[derive(Clone, Debug)]
pub struct Words {
    pub top: u16,
    pub characters: Vec<(u8, Option<Flash>)>,
}

#[derive(Clone, Debug, Default)]
pub struct Page {
    pub background: Colour,
    pub items: Vec<Item>,
    pub words: Vec<Words>,
    /// Tenths of a second.
    pub on: u8,
    pub off: u8,
}

impl Page {
    /// The classic colours of its pixels, so long after it appeared.
    pub fn paint(&self, panel: &Panel, millis: u64) -> Vec<u8> {
        let (rows, columns) = (usize::from(panel.rows), usize::from(panel.columns));
        let mut pixels = vec![self.background; rows * columns];
        for item in self.items.iter().filter(|item| lit(item.flash, millis)) {
            let area = item.area;
            for row in 0..area.height {
                let start = usize::from(area.top + row) * columns + usize::from(area.left);
                let line = pixels.iter_mut().skip(start).take(area.width.into());
                for (column, pixel) in (0..).zip(line) {
                    let colour = match &item.thing {
                        Thing::Rectangle(colour) => Some(*colour),
                        Thing::Character(character, colour) => {
                            font::lit(*character, row, column).then_some(*colour)
                        }
                        // Reading: bits that are not set are black in 5.12.7, and have the
                        // colour of the background in 6.4.2. The second is chosen.
                        Thing::Graphic(graphic, colour) => {
                            graphic.pixel(row, column, *colour, self.background)
                        }
                    };
                    if let Some(colour) = colour {
                        *pixel = colour;
                    }
                }
            }
        }
        pixels.iter().map(|pixel| panel.seen(*pixel)).collect()
    }

    pub fn read(&self, millis: u64) -> Vec<String> {
        let lines = self.words.iter().map(|words| -> String {
            words
                .characters
                .iter()
                .filter(|(_, flash)| lit(*flash, millis))
                .map(|(character, _)| char::from(*character))
                .collect()
        });
        lines.filter(|line| !line.trim().is_empty()).collect()
    }
}

/// The page that is on the sign so long after a message appeared, and for how long it has been
/// there. None while the sign is dark between two pages. A single page stays (5.5.13).
pub fn turned_to(pages: &[Page], millis: u64) -> Option<(&Page, u64)> {
    if let [page] = pages {
        return Some((page, millis));
    }
    let time = |page: &Page| (u64::from(page.on) * 100, u64::from(page.off) * 100);
    let round: u64 = pages.iter().map(|page| time(page).0 + time(page).1).sum();
    let mut left = millis % round.max(1);
    for page in pages {
        let (on, off) = time(page);
        if left < on {
            return Some((page, left));
        }
        left -= on;
        if left < off {
            return None;
        }
        left -= off;
    }
    None
}

/// The area of a character.
pub fn cell(left: u16, top: u16) -> Area {
    Area {
        left,
        top,
        width: WIDTH,
        height: HEIGHT,
    }
}
