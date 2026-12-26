//! Reads the markup language for messages (6) and puts everything in its place.

use std::collections::BTreeSet;

use crate::codes::{justify, syntax};
use crate::font::{self, CHARACTER_SPACING, HEIGHT, LINE_SPACING, WIDTH};
use crate::graphics::Graphics;
use crate::model::{Colour, Colours, Panel};
use crate::page::{Area, Flash, Item, Page, Thing, Words, cell};

/// dmsMaxNumberPages.
pub const MOST_PAGES: u8 = 6;
/// dmsMaxMultiStringLength. With everything else it fits into one frame.
pub const LONGEST: usize = 1000;

/// The bits of dmsSupportedMultiTags (5.5.23): everything but manufacturer specific tags (8),
/// moving text (9) and fields (14 to 26).
///
/// Reading: the document numbers the bits, and does not say where they are in the four octets.
/// Bit 0 is the low-order bit of the first octet here, as row 1 of a table is the low-order bit
/// of a status map that can grow (5.11.2.2.3.1).
pub const SUPPORTED: [u8; 4] = {
    let bits: u32 = 0b1111 | 0xF << 4 | 0xF << 10 | 0b111 << 27;
    bits.to_le_bytes()
};

/// The values that a tag without parameters stands for (5.5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Defaults {
    pub background: Colour,
    pub foreground: Colour,
    pub flash_on: u8,
    pub flash_off: u8,
    pub font: u8,
    pub line: u8,
    pub page: u8,
    pub page_on: u8,
    pub page_off: u8,
}

impl Defaults {
    /// The values that the document gives. It has none for the foreground.
    pub fn new(panel: &Panel) -> Self {
        Self {
            background: [0; 3],
            foreground: panel.foreground(),
            flash_on: 5,
            flash_off: 5,
            font: font::NUMBER,
            line: justify::MIDDLE,
            page: justify::MIDDLE,
            page_on: 30,
            page_off: 0,
        }
    }
}

/// What is wrong with a message: dmsMultiSyntaxError and dmsMultiSyntaxErrorPosition.
///
/// Reading: the position is that of the left bracket of a wrong tag, or of a wrong character.
/// Of text that is too wide, it is the first character that does not fit. Of lines that are too
/// many, it is the tag that began the first one that does not fit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mistake {
    pub error: u8,
    pub position: u16,
}

type Step<T = ()> = Result<T, Mistake>;

fn mistake<T>(error: u8, at: usize) -> Step<T> {
    let position = u16::try_from(at).unwrap_or(u16::MAX);
    Err(Mistake { error, position })
}

#[derive(Clone, Copy, Debug)]
struct Character {
    code: u8,
    at: usize,
    colour: Colour,
    flash: Option<Flash>,
    /// Pixels to the character before it, if there is one in this part of the line.
    gap: u16,
}

/// A line of text before anybody knows how wide it is.
#[derive(Clone, Debug)]
struct Line {
    /// Where the line begins in the message.
    at: usize,
    /// The spacing to the line above.
    gap: u16,
    page: u8,
    /// Its left, central and right part.
    parts: [Vec<Character>; 3],
    /// The last line justification that a tag has set on this line, or that has text.
    reached: u8,
}

impl Line {
    fn new(at: usize, gap: u16, page: u8) -> Self {
        Self {
            at,
            gap,
            page,
            parts: Default::default(),
            reached: 0,
        }
    }

    fn has_text(&self) -> bool {
        self.parts.iter().any(|part| !part.is_empty())
    }
}

fn width(part: &[Character]) -> u32 {
    let gaps: u32 = part.iter().skip(1).map(|one| u32::from(one.gap)).sum();
    part.len() as u32 * u32::from(WIDTH) + gaps
}

struct Composer<'a> {
    panel: &'a Panel,
    defaults: &'a Defaults,
    graphics: &'a Graphics,
    pages: Vec<Page>,
    used: BTreeSet<u8>,

    page: Page,
    /// Whether the page has text, a graphic or a rectangle already.
    begun: bool,
    /// The areas of the page that flash.
    flashing: Vec<Area>,
    /// The text rectangle, and the lines in it.
    area: Area,
    lines: Vec<Line>,
    line: Line,
    /// The last page justification that a tag has set in the rectangle, or that has text.
    reached: u8,

    // What the tags have set for whatever follows.
    background: Colour,
    foreground: Colour,
    flash: Option<Flash>,
    spacing: Option<u16>,
    line_justified: u8,
    page_justified: u8,
    page_time: (u8, u8),
}

/// The pages of a message, and the rows of the graphics on them.
pub fn compose(
    multi: &[u8],
    panel: &Panel,
    defaults: &Defaults,
    graphics: &Graphics,
) -> Step<(Vec<Page>, BTreeSet<u8>)> {
    let area = whole(panel);
    let mut composer = Composer {
        panel,
        defaults,
        graphics,
        pages: Vec::new(),
        used: BTreeSet::new(),
        page: Page::default(),
        begun: false,
        flashing: Vec::new(),
        area,
        lines: Vec::new(),
        line: Line::new(0, 0, defaults.page),
        reached: 0,
        background: defaults.background,
        foreground: defaults.foreground,
        flash: None,
        spacing: None,
        line_justified: defaults.line,
        page_justified: defaults.page,
        page_time: (defaults.page_on, defaults.page_off),
    };
    composer.read(multi)?;
    composer.end_page()?;
    Ok((composer.pages, composer.used))
}

fn whole(panel: &Panel) -> Area {
    Area {
        left: 0,
        top: 0,
        width: panel.columns,
        height: panel.rows,
    }
}

/// A number of a few digits and nothing else.
fn number(text: &str, digits: usize) -> Option<u16> {
    let sound = (1..=digits).contains(&text.len()) && text.bytes().all(|c| c.is_ascii_digit());
    sound.then(|| text.parse().ok()).flatten()
}

fn octet(text: &str) -> Option<u8> {
    number(text, 3)?.try_into().ok()
}

/// The version of a font or a graphic: four hexadecimal digits.
fn version(text: &str) -> Option<u16> {
    let sound = text.len() == 4 && text.bytes().all(|c| c.is_ascii_hexdigit());
    sound.then(|| u16::from_str_radix(text, 16).ok()).flatten()
}

/// Two times after their letters, as in `t10o5`. Either can be missing, and so can its number.
/// Returns them in the order in which they come.
fn times(text: &str) -> Option<Vec<(char, Option<&str>)>> {
    let mut found: Vec<(char, Option<&str>)> = Vec::new();
    let mut rest = text;
    while let Some(letter) = rest.chars().next() {
        if !matches!(letter, 't' | 'o') || found.iter().any(|(other, _)| *other == letter) {
            return None;
        }
        let after = rest.get(1..)?;
        let end = after
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(after.len());
        let (digits, next) = after.split_at_checked(end)?;
        found.push((letter, (!digits.is_empty()).then_some(digits)));
        rest = next;
    }
    Some(found)
}

impl Composer<'_> {
    fn read(&mut self, multi: &[u8]) -> Step {
        let mut at = 0;
        while let Some(octet) = multi.get(at) {
            let twice = multi.get(at + 1) == Some(octet);
            at += match octet {
                b'[' | b']' if twice => {
                    self.character((*octet).into(), at)?;
                    2
                }
                b']' => return mistake(syntax::TAG, at),
                b'[' => {
                    let rest = multi.get(at + 1..).unwrap_or_default();
                    let Some(length) = rest.iter().position(|octet| *octet == b']') else {
                        return mistake(syntax::TAG, at);
                    };
                    let tag = rest.get(..length).unwrap_or_default();
                    // The names and the parameters are the same in capitals (6.2.1).
                    match std::str::from_utf8(tag) {
                        Ok(tag) if tag.is_ascii() => self.tag(&tag.to_ascii_lowercase(), at)?,
                        _ => return mistake(syntax::TAG, at),
                    }
                    length + 2
                }
                _ => {
                    self.character((*octet).into(), at)?;
                    1
                }
            };
        }
        Ok(())
    }

    fn character(&mut self, code: u32, at: usize) -> Step {
        let Some(code) = u8::try_from(code).ok().filter(|c| font::has((*c).into())) else {
            return mistake(syntax::CHARACTER, at);
        };
        let character = Character {
            code,
            at,
            colour: self.foreground,
            flash: self.flash,
            // The spacing before a character is the one that applies to itself (6.4.17).
            gap: self.spacing.unwrap_or(CHARACTER_SPACING),
        };
        let [left, middle, right] = &mut self.line.parts;
        match self.line_justified {
            justify::FIRST => left.push(character),
            justify::MIDDLE => middle.push(character),
            _ => right.push(character),
        }
        self.line.reached = self.line_justified;
        self.reached = self.line.page;
        self.begun = true;
        Ok(())
    }

    fn tag(&mut self, tag: &str, at: usize) -> Step {
        // Those with a longer name come first. A field, moving text and manufacturer specific
        // tags are recognised by not being here.
        const NAMES: [&str; 17] = [
            "/fl", "/sc", "cb", "cf", "cr", "fl", "fo", "hc", "jl", "jp", "nl", "np", "pb", "pt",
            "sc", "tr", "g",
        ];
        let split = NAMES
            .iter()
            .find_map(|name| Some((*name, tag.strip_prefix(name)?)));
        let Some((name, text)) = split else {
            return mistake(syntax::TAG, at);
        };
        let parameters: Vec<_> = text.split(',').collect();
        let bad = Mistake {
            error: syntax::VALUE,
            position: u16::try_from(at).unwrap_or(u16::MAX),
        };
        match name {
            "/fl" | "/sc" | "np" if !text.is_empty() => return Err(bad),
            "/fl" => self.flash = None,
            "/sc" => self.spacing = None,
            "sc" => self.spacing = Some(number(text, 2).ok_or(bad)?),
            "np" => self.new_page(at)?,
            "nl" => {
                let gap = match text {
                    "" => LINE_SPACING,
                    _ => octet(text).ok_or(bad)?.into(),
                };
                let next = Line::new(at, gap, self.page_justified);
                self.lines.push(std::mem::replace(&mut self.line, next));
            }
            "jl" => self.justify_line(text, at)?,
            "jp" => self.justify_page(text, at)?,
            "cf" => {
                self.foreground = match text {
                    "" => self.defaults.foreground,
                    _ => self.colour(&parameters).ok_or(bad)?,
                };
            }
            "pb" | "cb" => {
                let colour = match (text, name) {
                    ("", _) => self.defaults.background,
                    // It has never had three parameters (6.4.1), though 5.5.23 lists them.
                    (_, "cb") if parameters.len() != 1 => return Err(bad),
                    _ => self.colour(&parameters).ok_or(bad)?,
                };
                // Reading: 6.4.1 speaks of the background of a part of the text, and 6.4.18 of
                // that of the page. Here [cb] does what [pb] does, only that it can come later.
                if name == "pb" && self.begun {
                    return mistake(syntax::CONFLICT, at);
                }
                self.background = colour;
            }
            "fl" => self.flash = self.flash(text).ok_or(bad)?,
            "pt" => self.page_time = self.page_time(text).ok_or(bad)?,
            "fo" => self.font(&parameters, at)?,
            "hc" => {
                let sound = (1..=4).contains(&text.len());
                let code = u32::from_str_radix(text, 16)
                    .ok()
                    .filter(|code| sound && !text.starts_with('+') && *code > 0);
                self.character(code.ok_or(bad)?, at)?;
            }
            "cr" => {
                let (place, colour) = parameters.split_at_checked(4).ok_or(bad)?;
                let area = self.rectangle(place).ok_or(bad)?;
                let colour = self.colour(colour).ok_or(bad)?;
                self.draw(Thing::Rectangle(colour), area, None, at)?;
            }
            "tr" => {
                let area = self.rectangle(&parameters).ok_or(bad)?;
                self.end_rectangle()?;
                self.begin_rectangle(area, at);
            }
            _ => self.graphic(&parameters, at)?,
        }
        Ok(())
    }

    /// One number in the scheme of the sign, or three on a sign of 24 bits.
    fn colour(&self, parameters: &[&str]) -> Option<Colour> {
        match parameters {
            [one] => self.panel.numbered(octet(one)?),
            [red, green, blue] if self.panel.colours == Colours::Full => {
                Some([octet(red)?, octet(green)?, octet(blue)?])
            }
            _ => None,
        }
    }

    /// The four numbers of 6.4.4 and 6.4.18: from 1, and with 0 for all that is left.
    fn rectangle(&self, parameters: &[&str]) -> Option<Area> {
        let [x, y, width, height] = parameters else {
            return None;
        };
        let side = |from: &str, length: &str, sign: u16| {
            let from = number(from, 5)?.checked_sub(1)?;
            let room = sign.checked_sub(from).filter(|room| *room > 0)?;
            let length = match number(length, 5)? {
                0 => room,
                length => length,
            };
            (length <= room).then_some((from, length))
        };
        let (left, width) = side(x, width, self.panel.columns)?;
        let (top, height) = side(y, height, self.panel.rows)?;
        Some(Area {
            left,
            top,
            width,
            height,
        })
    }

    /// The value of a justification tag. This sign has no `other`, and no full justification.
    fn justification(text: &str, default: u8, at: usize) -> Step<u8> {
        match text {
            "" => Ok(default),
            "2" => Ok(justify::FIRST),
            "3" => Ok(justify::MIDDLE),
            "4" => Ok(justify::LAST),
            _ => mistake(syntax::VALUE, at),
        }
    }

    fn justify_line(&mut self, text: &str, at: usize) -> Step {
        let to = Self::justification(text, self.defaults.line, at)?;
        // From left to right on each line. What an earlier line had does not count.
        if to < self.line.reached {
            return mistake(syntax::CONFLICT, at);
        }
        self.line_justified = to;
        self.line.reached = to;
        Ok(())
    }

    /// Reading: 6.4.11 forbids the tag after text on the same line, and has an example that does
    /// just that. The rule is kept, and the example fails.
    fn justify_page(&mut self, text: &str, at: usize) -> Step {
        let to = Self::justification(text, self.defaults.page, at)?;
        if self.line.has_text() || to < self.reached {
            return mistake(syntax::CONFLICT, at);
        }
        self.page_justified = to;
        self.line.page = to;
        self.reached = to;
        Ok(())
    }

    /// None in the middle if the text shall not flash.
    fn flash(&self, text: &str) -> Option<Option<Flash>> {
        let times = times(text)?;
        let value = |letter: char, default: u8| {
            let given = times.iter().find(|(found, _)| *found == letter);
            match given.and_then(|(_, digits)| *digits) {
                Some(digits) => number(digits, 2)?.try_into().ok(),
                None => Some(default),
            }
        };
        let flash = Flash {
            on: value('t', self.defaults.flash_on)?,
            off: value('o', self.defaults.flash_off)?,
            off_first: times.first().is_some_and(|(letter, _)| *letter == 'o'),
        };
        Some((flash.on > 0 && flash.off > 0).then_some(flash))
    }

    /// The name of the tag is `pt`, so the time on comes first and has no letter left.
    fn page_time(&self, text: &str) -> Option<(u8, u8)> {
        let (on, off) = match text.split_once('o') {
            Some((on, off)) => (on, off),
            None => (text, ""),
        };
        let value = |text: &str, default: u8| match text {
            "" => Some(default),
            _ => octet(text),
        };
        let on = value(on, self.defaults.page_on).filter(|on| *on > 0)?;
        Some((on, value(off, self.defaults.page_off)?))
    }

    fn font(&mut self, parameters: &[&str], at: usize) -> Step {
        let (name, id) = match parameters {
            [name] => (*name, None),
            [name, id] => (*name, Some(version(id))),
            _ => return mistake(syntax::VALUE, at),
        };
        let number = match name {
            "" => Some(self.defaults.font),
            _ => octet(name).filter(|number| *number > 0),
        };
        match (number, id) {
            (None, _) | (_, Some(None)) => mistake(syntax::VALUE, at),
            (Some(number), _) if number != font::NUMBER => mistake(syntax::FONT, at),
            (_, Some(Some(id))) if id != font::version() => mistake(syntax::FONT_ID, at),
            _ => Ok(()),
        }
    }

    fn graphic(&mut self, parameters: &[&str], at: usize) -> Step {
        let (name, place, id) = match parameters {
            [name] => (*name, ("1", "1"), None),
            [name, x, y] => (*name, (*x, *y), None),
            [name, x, y, id] => (*name, (*x, *y), Some(version(id))),
            _ => return mistake(syntax::VALUE, at),
        };
        let from = |text| number(text, 5).and_then(|number| number.checked_sub(1));
        let values = (octet(name), from(place.0), from(place.1));
        let (Some(name @ 1..), Some(left), Some(top)) = values else {
            return mistake(syntax::VALUE, at);
        };
        if id == Some(None) {
            return mistake(syntax::VALUE, at);
        }
        // Reading: a graphic whose bitmap is still being changed is as good as none.
        let Some((row, graphic)) = self.graphics.numbered(name) else {
            return mistake(syntax::GRAPHIC, at);
        };
        if id.flatten().is_some_and(|id| id != graphic.id) {
            return mistake(syntax::GRAPHIC_ID, at);
        }
        let (width, height) = (graphic.width, u16::from(graphic.height));
        let fits = |from: u16, length: u16, sign: u16| {
            from.checked_add(length).is_some_and(|end| end <= sign)
        };
        if !fits(left, width, self.panel.columns) || !fits(top, height, self.panel.rows) {
            return mistake(syntax::VALUE, at);
        }
        let area = Area {
            left,
            top,
            width,
            height,
        };
        self.used.insert(row);
        let thing = Thing::Graphic(graphic.clone(), self.foreground);
        self.draw(thing, area, self.flash, at)
    }

    /// Nothing may lie over a part that flashes (6.4.18). Reading: of a text rectangle, only the
    /// characters count. Otherwise no text could follow a graphic that flashes.
    fn draw(&mut self, thing: Thing, area: Area, flash: Option<Flash>, at: usize) -> Step {
        if self.flashing.iter().any(|other| other.overlaps(&area)) {
            return mistake(syntax::CONFLICT, at);
        }
        if flash.is_some() {
            self.flashing.push(area);
        }
        self.begun = true;
        self.page.items.push(Item { thing, area, flash });
        Ok(())
    }

    fn begin_rectangle(&mut self, area: Area, at: usize) {
        self.area = area;
        self.lines.clear();
        self.line = Line::new(at, 0, self.page_justified);
        self.reached = 0;
    }

    /// Text is drawn when its rectangle ends, over everything that came before (6.4.18).
    fn end_rectangle(&mut self) -> Step {
        let next = Line::new(0, 0, self.page_justified);
        self.lines.push(std::mem::replace(&mut self.line, next));
        let lines = std::mem::take(&mut self.lines);
        if !lines.iter().any(Line::has_text) {
            return Ok(());
        }
        let mut free = 0;
        for block in [justify::FIRST, justify::MIDDLE, justify::LAST] {
            // The lines with this page justification, and how far each is below the first.
            let mut placed: Vec<(&Line, u16)> = Vec::new();
            let mut height = 0;
            for line in lines.iter().filter(|line| line.page == block) {
                if !placed.is_empty() {
                    height += u32::from(line.gap);
                }
                if height + u32::from(HEIGHT) > self.area.height.into() {
                    return mistake(syntax::TOO_BIG, line.at);
                }
                placed.push((line, height as u16));
                height += u32::from(HEIGHT);
            }
            let Some((first, _)) = placed.first() else {
                continue;
            };
            let spare = self.area.height - height as u16;
            // With an odd number of rows left, the spare one is below.
            let top = match block {
                justify::FIRST => 0,
                justify::MIDDLE => spare / 2,
                _ => spare,
            };
            if top < free {
                return mistake(syntax::TOO_BIG, first.at);
            }
            free = top + height as u16;
            for (line, below) in placed {
                self.draw_line(line, self.area.top + top + below)?;
            }
        }
        Ok(())
    }

    fn draw_line(&mut self, line: &Line, top: u16) -> Step {
        let room = u32::from(self.area.width);
        let mut free = 0;
        let mut words = Vec::new();
        for (part, justified) in line.parts.iter().zip(justify::FIRST..) {
            let Some(first) = part.first() else {
                continue;
            };
            if width(part) > room {
                let fits = |count: &usize| width(part.get(..*count).unwrap_or(part)) > room;
                let wrong = (1..=part.len()).find(fits).and_then(|n| part.get(n - 1));
                return mistake(syntax::TOO_BIG, wrong.unwrap_or(first).at);
            }
            let spare = room - width(part);
            // With an odd number of pixels left, the spare one is after the text.
            let start = match justified {
                justify::FIRST => 0,
                justify::MIDDLE => spare / 2,
                _ => spare,
            };
            if start < free {
                return mistake(syntax::TOO_BIG, first.at);
            }
            if !words.is_empty() {
                words.push((b' ', None));
            }
            let mut left = start;
            for (index, character) in part.iter().enumerate() {
                if index > 0 {
                    left += u32::from(character.gap);
                }
                let area = cell(self.area.left + left as u16, top);
                let thing = Thing::Character(character.code, character.colour);
                self.draw(thing, area, character.flash, character.at)?;
                words.push((character.code, character.flash));
                left += u32::from(WIDTH);
            }
            free = left;
        }
        if !words.is_empty() {
            self.page.words.push(Words {
                top,
                characters: words,
            });
        }
        Ok(())
    }

    fn end_page(&mut self) -> Step {
        self.end_rectangle()?;
        let mut page = std::mem::take(&mut self.page);
        page.background = self.background;
        (page.on, page.off) = self.page_time;
        page.words.sort_by_key(|words| words.top);
        self.pages.push(page);
        Ok(())
    }

    fn new_page(&mut self, at: usize) -> Step {
        self.end_page()?;
        if self.pages.len() >= MOST_PAGES.into() {
            return mistake(syntax::PAGES, at);
        }
        self.begun = false;
        self.flashing.clear();
        self.begin_rectangle(whole(self.panel), at);
        Ok(())
    }
}
