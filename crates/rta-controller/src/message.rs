use std::time::Duration;

use crate::codes::Refusal;

/// The most frames in a message, and the most entries in a plan.
pub const MOST_PARTS: usize = 6;

/// A stored message (3.6.3.13).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub revision: u8,
    /// How long the sign is dark after each frame.
    transition: Duration,
    /// The frames, and how long each is on.
    parts: Vec<(u8, Duration)>,
}

/// Splits the definitions of a message or a plan, `N` bytes each and at most six. A first byte
/// of zero ends them, and after it only zeros may follow.
///
/// A list of fewer than six without a zero at its end is an error of length: the zero is how
/// the document says that a list may be shorter.
pub fn definitions<const N: usize>(list: &[u8]) -> Result<&[[u8; N]], Refusal> {
    let (all, rest) = list.as_chunks::<N>();
    let count = all
        .iter()
        .position(|definition| definition.first() == Some(&0))
        .unwrap_or(all.len());
    let (found, after) = all.split_at(count);
    let ended = !after.is_empty() || rest.first() == Some(&0);
    let zeros = after
        .as_flattened()
        .iter()
        .chain(rest)
        .all(|byte| *byte == 0);
    let full = found.len() == MOST_PARTS && list.len() == MOST_PARTS * N;
    if found.is_empty() || list.len() > MOST_PARTS * N || !(full || ended && zeros) {
        return Err(Refusal::Length);
    }
    Ok(found)
}

impl Message {
    /// Reads the message that sets it, and returns its number too.
    pub fn read(message: &[u8]) -> Result<(u8, Self), Refusal> {
        let [_, id, revision, transition, list @ ..] = message else {
            return Err(Refusal::Length);
        };
        let parts = definitions::<2>(list)?;
        // Message 0 cannot be set. The document has no error code for that.
        if *id == 0 {
            return Err(Refusal::Syntax);
        }
        let read = Self {
            revision: *revision,
            transition: Duration::from_millis(u64::from(*transition) * 10),
            parts: parts
                .iter()
                .map(|[frame, on]| (*frame, Duration::from_millis(u64::from(*on) * 100)))
                .collect(),
        };
        Ok((*id, read))
    }

    pub fn frames(&self) -> impl Iterator<Item = u8> {
        self.parts.iter().map(|(frame, _)| *frame)
    }

    /// Whether frames lie on top of each other: all but the last may be on without end.
    pub fn overlays(&self) -> bool {
        self.parts
            .split_last()
            .is_some_and(|(_, others)| others.iter().any(|(_, on)| on.is_zero()))
    }

    /// Whether the last frame stays on.
    fn stays(&self) -> bool {
        self.parts.last().is_some_and(|(_, on)| on.is_zero())
    }

    /// How long all frames with a time take, with the dark after each.
    fn round(&self) -> Duration {
        let timed = self.parts.iter().filter(|(_, on)| !on.is_zero());
        timed.map(|(_, on)| *on + self.transition).sum()
    }

    /// Where in a round a message is that has been on for so long, or None when its last frame
    /// has come to stay.
    fn position(&self, elapsed: Duration) -> Option<Duration> {
        let round = self.round();
        if self.stays() && elapsed >= round {
            return None;
        }
        let millis = elapsed.as_millis().checked_rem(round.as_millis())?;
        Some(Duration::from_millis(u64::try_from(millis).unwrap_or(0)))
    }

    /// The frames that are lit when the message has been on for so long, the lowest first, and
    /// the one whose turn it is. Nothing in a transition: that also darkens the frames that
    /// are always on. A message of one frame has a transition between its end and its start.
    pub fn lit(&self, elapsed: Duration) -> (Vec<u8>, u8) {
        let last = self.parts.len().saturating_sub(1);
        let turn = match self.position(elapsed) {
            None => last,
            Some(mut position) => {
                let mut turn = None;
                for (index, (_, on)) in self.parts.iter().enumerate() {
                    if on.is_zero() {
                        continue;
                    }
                    if position < *on {
                        turn = Some(index);
                        break;
                    }
                    position -= *on;
                    if position < self.transition {
                        break;
                    }
                    position -= self.transition;
                }
                match turn {
                    Some(turn) => turn,
                    None => return (Vec::new(), 0),
                }
            }
        };
        let always = |index: usize, on: &Duration| on.is_zero() && index != last;
        let lit = self
            .parts
            .iter()
            .enumerate()
            .filter(|(index, (_, on))| *index == turn || always(*index, on))
            .map(|(_, (frame, _))| *frame)
            .collect();
        let frame = self.parts.get(turn).map_or(0, |(frame, _)| *frame);
        (lit, frame)
    }

    /// How long until everything in it has been seen, for a message that has been on for so
    /// long: the end of the last time of a round. A frame that stays has no end to wait for.
    pub fn completes_in(&self, elapsed: Duration) -> Duration {
        match self.position(elapsed) {
            None => Duration::ZERO,
            Some(position) if self.stays() => self.round().saturating_sub(position),
            Some(position) => self
                .round()
                .saturating_sub(self.transition)
                .saturating_sub(position),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(transition: u8, list: &[u8]) -> Message {
        let bytes = [&[0x0C, 1, 1, transition], list].concat();
        Message::read(&bytes).unwrap().1
    }

    fn lit(message: &Message, millis: u64) -> (Vec<u8>, u8) {
        message.lit(Duration::from_millis(millis))
    }

    #[test]
    fn frames_take_turns_and_the_transition_is_dark() {
        // Frame 10 for 1 s and frame 20 for 2 s, 0.5 s apart.
        let message = message(50, &[10, 10, 20, 20, 0]);
        for (at, frame) in [(0, 10), (999, 10), (1000, 0), (1499, 0), (1500, 20)] {
            assert_eq!(lit(&message, at).1, frame, "{at}");
        }
        assert_eq!(lit(&message, 3499), (vec![20], 20));
        assert_eq!(lit(&message, 3500), (vec![], 0));
        assert_eq!(lit(&message, 4000), (vec![10], 10));
        let left = |at| message.completes_in(Duration::from_millis(at)).as_millis();
        assert_eq!((left(0), left(3400), left(3600)), (3500, 100, 0));
    }

    /// The first example of 3.6.3.13.
    #[test]
    fn a_last_frame_without_a_time_stays() {
        let message = message(0, &[10, 100, 20, 0, 0]);
        assert_eq!(lit(&message, 9_999), (vec![10], 10));
        assert_eq!(lit(&message, 10_000), (vec![20], 20));
        assert_eq!(lit(&message, u64::MAX), (vec![20], 20));
        assert!(!message.overlays());
    }

    /// The second and the third example of 3.6.3.13.
    #[test]
    fn frames_without_a_time_lie_under_the_others() {
        let accident = message(10, &[10, 0, 20, 20, 30, 20, 0]);
        assert!(accident.overlays());
        assert_eq!(lit(&accident, 0), (vec![10, 20], 20));
        assert_eq!(lit(&accident, 2_050), (vec![], 0));
        assert_eq!(lit(&accident, 2_100), (vec![10, 30], 30));
        let ring = message(0, &[1, 0, 2, 0, 0]);
        assert_eq!(lit(&ring, 5), (vec![1, 2], 2));
    }

    #[test]
    fn lists_end_with_a_zero_or_are_full() {
        let count = |list: &[u8]| definitions::<2>(list).map(<[_]>::len);
        assert_eq!(count(&[1, 1, 0]), Ok(1));
        assert_eq!(count(&[1, 1, 0, 0]), Ok(1));
        assert_eq!(count(&[1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]), Ok(1));
        assert_eq!(count(&[1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6]), Ok(6));
        for wrong in [
            &[] as &[u8],
            &[0],
            &[1],
            &[1, 1],
            &[1, 1, 2],
            &[1, 1, 0, 5],
            &[1, 1, 0, 0, 2, 2],
            &[1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 0],
            &[1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        ] {
            assert_eq!(count(wrong), Err(Refusal::Length), "{wrong:?}");
        }
    }
}
