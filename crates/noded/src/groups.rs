//! Which speed signs act together (spec 036, A5 to A7).

use std::collections::{BTreeMap, BTreeSet};

use caudalis_control::{Corridor, Gantry, RoadModel};
use caudalis_gateway::Routes;
use caudalis_host::{BadSettings, Line};
use caudalis_proto::DeviceId;

use crate::read_road;

/// The longest group on whose way the usual limit may change.
const SHORT_M: u32 = 100;

/// What a road version says about groups.
#[derive(Default)]
pub(crate) struct Groups {
    /// Signs no further apart than this are put together.
    pub within_m: Option<u32>,
    /// Those that somebody has put together, or keeps apart.
    pub by_hand: Vec<(Vec<DeviceId>, Line)>,
}

impl Groups {
    /// Puts the speed signs together that stand alone at their places.
    pub fn apply(self, road: &mut RoadModel) -> Result<(), BadSettings> {
        if self.within_m.is_none() && self.by_hand.is_empty() {
            return Ok(());
        }
        let mut named = BTreeSet::new();
        for (signs, line) in &self.by_hand {
            let mut corridors = BTreeSet::new();
            for sign in signs {
                if !named.insert(sign) {
                    return Err(line.wrong(format!("{sign} is in two groups")));
                }
                let mut on = road.corridors.iter().filter(|(_, corridor)| {
                    let mut gantries = corridor.gantries.iter().filter(|g| is_alone(g));
                    gantries.any(|gantry| gantry.speed.contains(sign))
                });
                let Some((id, _)) = on.next() else {
                    let problem = format!("{sign} is no speed sign with a place of its own");
                    return Err(line.wrong(problem));
                };
                corridors.insert(id);
            }
            match corridors.len() {
                0 => return Err(line.wrong("which signs?")),
                1 => {}
                _ => return Err(line.wrong("these signs are not on the same carriageway")),
            }
        }
        for corridor in road.corridors.values_mut() {
            self.on(corridor)?;
        }
        Ok(())
    }

    fn on(&self, corridor: &mut Corridor) -> Result<(), BadSettings> {
        // In the order of the file, which is from left to right.
        let mut at = Vec::new();
        for gantry in corridor.gantries.iter().filter(|g| is_alone(g)) {
            at.extend(gantry.speed.iter().map(|sign| (gantry.position_m, sign)));
        }
        let place: BTreeMap<_, _> = at.iter().map(|(at, sign)| (*sign, *at)).collect();
        let by_hand = self.by_hand.iter();
        let by_hand = by_hand.filter(|(signs, _)| signs.iter().all(|s| place.contains_key(s)));
        let by_hand: Vec<_> = by_hand.collect();
        let mut free = place.clone();
        for (signs, _) in &by_hand {
            free.retain(|sign, _| !signs.contains(sign));
        }
        let others = corridor.gantries.iter().filter(|g| !is_alone(g));
        let others = others.filter(|g| !g.speed.is_empty() || !g.lanes.is_empty());
        let others: BTreeSet<_> = others.map(|g| g.position_m).collect();
        let chosen = place.iter().filter(|(sign, _)| !free.contains_key(*sign));
        let chosen: BTreeSet<_> = chosen.map(|(_, at)| *at).collect();
        let between = |first: u32, last: u32| {
            let mut other = others.range(first..=last).chain(chosen.range(first..=last));
            other.next().is_some()
        };

        // By the rule, in the direction of travel.
        let within_m = self.within_m.unwrap_or(0);
        let mut ahead: Vec<_> = free.iter().map(|(sign, at)| (*at, *sign)).collect();
        ahead.sort();
        let mut groups: Vec<(BTreeSet<&DeviceId>, bool)> = Vec::new();
        let mut first_m = None;
        for (at, sign) in ahead {
            let near = first_m.is_some_and(|first| at - first <= within_m && !between(first, at));
            match groups.last_mut().filter(|_| near) {
                Some((group, _)) => _ = group.insert(sign),
                None => {
                    first_m = Some(at);
                    groups.push(([sign].into(), false));
                }
            }
        }
        for (signs, line) in &by_hand {
            let of = |sign: &DeviceId| place.get(sign).copied();
            let ends = signs.iter().filter_map(of);
            let (Some(first), Some(last)) = (ends.clone().min(), ends.max()) else {
                continue;
            };
            let mut others_at = place.iter().filter(|(sign, _)| !signs.contains(sign));
            if let Some((sign, _)) = others_at.find(|(_, at)| (first..=last).contains(*at)) {
                let problem = match first == last {
                    true => format!("{sign} is at exactly the same place, so it shows the same"),
                    false => format!("{sign} stands between them"),
                };
                return Err(line.wrong(problem));
            }
            if first < last && others.range(first..=last).next().is_some() {
                return Err(line.wrong("signs over the lanes stand between them"));
            }
            let mut changes = corridor.limits.range(first..=last);
            if last - first > SHORT_M && changes.any(|(at, _)| *at > first) {
                let problem = format!("the usual limit changes between them, over {SHORT_M} m");
                return Err(line.wrong(problem));
            }
            groups.push((signs.iter().collect(), true));
        }

        let gantries = groups.into_iter().map(|(signs, by_hand)| {
            let places = at.iter().filter(|(_, sign)| signs.contains(sign));
            let lowest = places
                .clone()
                .min_by_key(|(at, _)| (corridor.normal_at(*at), *at));
            let position_m = lowest.map_or(0, |(at, _)| *at);
            let elsewhere = places.clone().filter(|(at, _)| *at != position_m);
            Gantry {
                position_m,
                speed: places.clone().map(|(_, sign)| (*sign).clone()).collect(),
                stands_m: elsewhere.map(|(at, sign)| ((*sign).clone(), *at)).collect(),
                by_hand,
                ..Gantry::default()
            }
        });
        let gantries: Vec<_> = gantries.collect();
        corridor.gantries.retain(|gantry| !is_alone(gantry));
        corridor.gantries.extend(gantries);
        Ok(())
    }
}

/// Whether there is nothing but speed signs.
fn is_alone(gantry: &Gantry) -> bool {
    !gantry.speed.is_empty() && gantry.lanes.is_empty() && gantry.message.is_none()
}

/// The text of a road version in which exactly these speed signs act together, or for which the rule decides again if
/// `by_rule`. One sign alone is kept apart. The new version is checked as any other.
pub fn regroup(
    text: &str,
    signs: &[DeviceId],
    by_rule: bool,
) -> Result<(String, RoadModel, Routes), BadSettings> {
    let named = |word: &str| signs.iter().any(|sign| sign.as_str() == word);
    let mut lines = Vec::new();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        if words.next() != Some("group") {
            lines.push(line.to_owned());
            continue;
        }
        let words = words.take_while(|word| !word.starts_with('#'));
        let left: Vec<_> = words.filter(|word| !named(word)).collect();
        if !left.is_empty() {
            lines.push(format!("group {}", left.join(" ")));
        }
    }
    if !by_rule {
        let signs: Vec<_> = signs.iter().map(DeviceId::as_str).collect();
        lines.push(format!("group {}", signs.join(" ")));
    }
    let text = lines.join("\n") + "\n";
    let (road, routes) = read_road(&text)?;
    Ok((text, road, routes))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Speed signs `s<position>` on one corridor, whose limit changes at 1,000.
    fn text(places: &[u32], more: &str) -> String {
        let gantry = |at: &u32| format!("gantry n {at} speed s{at}\n");
        let signs: Vec<_> = places.iter().map(|at| format!("s{at}")).collect();
        format!(
            "version 1\ncorridor n 100 20 2\nlimit n 1000 80\n{}{more}\nfield-processor f {}\n",
            places.iter().map(gantry).collect::<String>(),
            signs.join(" "),
        )
    }

    /// The groups in the direction of travel: their place, the signs, and whether they are by hand.
    fn groups(text: &str) -> Vec<(u32, String, bool)> {
        let (road, _) = read_road(text).unwrap();
        let gantries = road.corridors["n"].gantries.iter();
        let mut groups: Vec<_> = gantries
            .filter(|g| is_alone(g))
            .map(|g| {
                let signs: Vec<_> = g.speed.iter().map(DeviceId::as_str).collect();
                (g.position_m, signs.join(" "), g.by_hand)
            })
            .collect();
        groups.sort();
        groups
    }

    fn one(at: u32, signs: &str) -> (u32, String, bool) {
        (at, signs.to_owned(), false)
    }

    /// 036 AC3. The first sign of a group counts, not the one before.
    #[test]
    fn signs_within_the_distance_are_a_group() {
        let places = [100, 200, 201, 300, 500];
        let apart = places.map(|at| one(at, &format!("s{at}")));
        assert_eq!(groups(&text(&places, "")), apart);
        let expected = [
            one(100, "s100 s200"),
            one(201, "s201 s300"),
            one(500, "s500"),
        ];
        assert_eq!(groups(&text(&places, "group-within 100")), expected);
        // The left one is that which stands in the file first, wherever that is.
        assert_eq!(
            groups(&text(&[72, 16], "group-within 100")),
            [one(16, "s72 s16")]
        );
        let (road, _) = read_road(&text(&[72, 16], "group-within 100")).unwrap();
        assert_eq!(
            road.corridors["n"].gantries[0].stands_m,
            [("s72".into(), 72)].into()
        );
    }

    /// 036 A7: no sign shows more than the limit where it stands.
    #[test]
    fn a_group_has_the_lowest_usual_limit() {
        assert_eq!(
            groups(&text(&[980, 1_010, 1_020], "group-within 100")),
            [one(1_010, "s980 s1010 s1020")]
        );
    }

    #[test]
    fn signs_over_the_lanes_keep_them_apart() {
        let between = "group-within 100\ngantry n 120 lane 1 l\nfield-processor g l";
        assert_eq!(
            groups(&text(&[100, 150], between)),
            [one(100, "s100"), one(150, "s150")]
        );
        // A message sign has no speed.
        let between = "group-within 100\ngantry n 120 message m\nfield-processor g m";
        assert_eq!(groups(&text(&[100, 150], between)), [one(100, "s100 s150")]);
    }

    /// 036 AC3 and A6.
    #[test]
    fn a_group_by_hand_counts_before_the_rule() {
        let places = [100, 150, 190, 400];
        let hand = |at: u32, signs: &str| (at, signs.to_owned(), true);
        assert_eq!(
            groups(&text(&places, "group-within 100\ngroup s190 s400")),
            [one(100, "s100 s150"), hand(190, "s190 s400")]
        );
        // The one apart also parts the others.
        assert_eq!(
            groups(&text(&places, "group-within 100\ngroup s150")),
            [
                one(100, "s100"),
                hand(150, "s150"),
                one(190, "s190"),
                one(400, "s400")
            ]
        );
    }

    #[test]
    fn groups_that_make_no_sense_are_refused() {
        let wired = "\ncorridor m 100 20 2\ngantry m 5 speed x\ngantry n 210 lane 1 l\n\
                     gantry n 700 speed a speed b\nfield-processor g x l a b";
        for (group, problem) in [
            ("group s100 s300", "s150 stands between them"),
            ("group s150 s300", "signs over the lanes stand between"),
            ("group s100 x", "not on the same carriageway"),
            ("group s100 l", "l is no speed sign with a place"),
            ("group s100 nobody", "nobody is no speed sign"),
            ("group s100\ngroup s100", "in two groups"),
            ("group", "which signs"),
            ("group a", "b is at exactly the same place"),
            (
                "group s950 s1060",
                "the usual limit changes between them, over 100 m",
            ),
            ("group-within 1\ngroup-within 1", "only once"),
        ] {
            let places = [100, 150, 300, 950, 1_060];
            let error = read_road(&text(&places, &format!("{group}{wired}"))).unwrap_err();
            assert!(error.to_string().contains(problem), "{group}: {error}");
        }
    }

    /// 036 AC4.
    #[test]
    fn a_change_replaces_what_was_said_of_these_signs() {
        let before = text(
            &[100, 150, 190, 400],
            "group-within 100\ngroup s100 s150 s190 # as asked",
        );
        let signs = |ids: &[&str]| ids.iter().map(|id| (*id).into()).collect::<Vec<DeviceId>>();
        let hand = |at: u32, signs: &str| (at, signs.to_owned(), true);
        let (after, road, _) = regroup(&before, &signs(&["s190", "s400"]), false).unwrap();
        let both = [hand(100, "s100 s150"), hand(190, "s190 s400")];
        assert_eq!(groups(&after), both);
        assert_eq!(road, read_road(&after).unwrap().0);
        // Back to the rule for all of them.
        let all = signs(&["s100", "s150", "s190", "s400"]);
        let (after, ..) = regroup(&after, &all, true).unwrap();
        assert_eq!(
            groups(&after),
            [one(100, "s100 s150 s190"), one(400, "s400")]
        );
        assert!(!after.contains("group s"));
        assert!(regroup(&before, &signs(&["s100", "s400"]), false).is_err());
    }
}
