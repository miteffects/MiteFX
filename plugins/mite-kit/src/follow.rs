//! The song as it was read and as it is now: where every stretch of a track's sound has gone since
//! ALIGN, so that what was found follows its items when they are moved, split, trimmed, copied or
//! played at another rate.
//!
//! Nothing is guessed: a stretch that was not read then ([`Seg::was`] is `None`) is left whole.

use std::collections::HashMap;

pub use mite_plugin::reaper::Piece;

/// Shorter than this, s, is rounding, not a stretch.
const DUST_S: f64 = 1e-3;
/// Two times this near, s, are one.
const SAME_S: f64 = 2e-5;
/// Items lined up closer than this, s, still belong together.
const TOGETHER_S: f64 = 1e-4;

/// A stretch of the song now, and where it was when it was read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Seg {
    pub from: f64,
    pub to: f64,
    /// Where `from` was; `None`: not read.
    pub was: Option<f64>,
    /// How fast it goes through what was.
    pub slope: f64,
    /// It can be nothing else: its item, or the only one that had this sound.
    pub sole: bool,
}

impl Seg {
    pub fn was_at(&self, t: f64) -> Option<f64> {
        self.was.map(|w| w + (t - self.from) * self.slope)
    }

    /// Where in the song it is now, what was at `was`; `None` when it is not in here. (A hit is
    /// heard a moment before an item split on it begins.)
    pub fn now_at(&self, was: f64) -> Option<f64> {
        const EARLY_S: f64 = 0.01;
        let w = self.was?;
        let end = w + (self.to - self.from) * self.slope;
        (w - EARLY_S..end - EARLY_S).contains(&was).then(|| (self.from + (was - w) / self.slope).max(0.0))
    }
}

/// Where everything in `now` was in `was`; in order.
pub fn follow(was: &[Piece], now: &[Piece]) -> Vec<Seg> {
    let mut by_file: HashMap<u64, Vec<&Piece>> = HashMap::new();
    was.iter().for_each(|p| by_file.entry(p.file).or_default().push(p));
    let mut out: Vec<Seg> = Vec::new();
    for p in now.iter().filter(|p| p.len > 0.0 && p.rate > 0.0) {
        let end = p.from + p.len * p.rate;
        // The same item first, then what is where it was, then whatever had this sound.
        let mut had: Vec<(u8, &Piece)> = by_file.get(&p.file).into_iter().flatten().filter(|o| o.from < end && o.from + o.len * o.rate > p.from).map(|o| {
            let stays = (o.rate - p.rate).abs() < 1e-9 && ((o.at - o.from / o.rate) - (p.at - p.from / p.rate)).abs() < SAME_S;
            (if o.id == p.id { 0 } else if stays { 1 } else { 2 }, *o)
        }).collect();
        had.sort_by_key(|h| h.0);
        let others = had.len();
        let mut left = vec![(p.from, end)];
        let first = out.len();
        let mut add = |a: f64, b: f64, o: Option<(u8, &Piece)>| {
            let at = |s: f64| p.at + (s - p.from) / p.rate;
            out.push(Seg { from: at(a), to: at(b), was: o.map(|(_, o)| o.at + (a - o.from) / o.rate), slope: o.map_or(1.0, |(_, o)| p.rate / o.rate), sole: o.is_none_or(|o| o.0 == 0 || others == 1) });
        };
        for o in had {
            let (from, to) = (o.1.from, o.1.from + o.1.len * o.1.rate);
            left = left.into_iter().flat_map(|(a, b)| {
                let (x, y) = (a.max(from), b.min(to));
                if y - x < DUST_S * p.rate {
                    return vec![(a, b)];
                }
                add(x, y, Some(o));
                vec![(a, x), (y, b)]
            }).filter(|(a, b)| b - a >= DUST_S * p.rate).collect();
        }
        left.into_iter().for_each(|(a, b)| add(a, b, None));
        // (What dust was left out goes to its neighbour.)
        let its = &mut out[first..];
        its.sort_by(|a, b| a.from.total_cmp(&b.from));
        for k in 0..its.len() {
            let to = its.get(k + 1).map_or(p.at + p.len, |n| n.from);
            its[k].to = to;
        }
        if let Some(s) = its.first_mut() {
            s.was = s.was_at(p.at);
            s.from = p.at;
        }
    }
    out.sort_by(|a, b| a.from.total_cmp(&b.from));
    // One stretch, however often it was split.
    let mut one: Vec<Seg> = Vec::with_capacity(out.len());
    for s in out {
        if let Some(l) = one.last_mut() {
            let goes_on = match (l.was_at(s.from), s.was) {
                (Some(a), Some(b)) => (a - b).abs() < SAME_S && (l.slope - s.slope).abs() < 1e-9,
                (None, None) => true,
                _ => false,
            };
            if goes_on && s.from <= l.to + SAME_S {
                l.to = l.to.max(s.to);
                l.sole &= s.sole;
                continue;
            }
        }
        one.push(s);
    }
    one
}

/// How much of it was not read, s.
pub fn unread(segs: &[Seg]) -> f64 {
    segs.iter().filter(|s| s.was.is_none()).map(|s| s.to - s.from).sum()
}

/// Whether some of `a` has moved against what sounds at the same time in `b`: the two do not line
/// up any more. (Only where both are known for certain.)
pub fn apart(a: &[Seg], b: &[Seg]) -> bool {
    let known = |s: &&Seg| s.was.is_some() && s.sole;
    a.iter().filter(known).any(|x| b.iter().filter(known).any(|y| {
        let (from, to) = (x.from.max(y.from), x.to.min(y.to));
        // (Two items in a crossfade are not together.)
        to - from > 0.05 && [from, to].iter().any(|t| x.was_at(*t).zip(y.was_at(*t)).is_some_and(|(p, q)| (p - q).abs() > TOGETHER_S))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(id: u64, at: f64, len: f64, from: f64, rate: f64) -> Piece {
        Piece { id, file: 7, at, len, from, rate }
    }

    #[test]
    fn nothing_moved_is_one_stretch_however_it_is_split() {
        let was = [piece(1, 2.0, 10.0, 0.5, 1.0)];
        assert_eq!(follow(&was, &was), [Seg { from: 2.0, to: 12.0, was: Some(2.0), slope: 1.0, sole: true }]);
        // (Split with an overlap, as REAPER crossfades.)
        let s = follow(&was, &[piece(1, 2.0, 4.0, 0.5, 1.0), piece(2, 5.99, 6.01, 4.49, 1.0)]);
        assert_eq!(s.len(), 1, "{s:?}");
        assert!((s[0].to - 12.0).abs() < 1e-9);
    }

    #[test]
    fn a_moved_a_copied_and_a_faster_item_are_followed() {
        let was = [piece(1, 2.0, 10.0, 0.0, 1.0)];
        // The second half 3 s later, a copy of its start at 30 s, twice as fast.
        let s = follow(&was, &[piece(1, 2.0, 5.0, 0.0, 1.0), piece(2, 10.0, 5.0, 5.0, 1.0), piece(3, 30.0, 1.0, 0.0, 2.0)]);
        assert_eq!(s.iter().map(|s| (s.from, s.was, s.slope)).collect::<Vec<_>>(), [(2.0, Some(2.0), 1.0), (10.0, Some(7.0), 1.0), (30.0, Some(2.0), 2.0)]);
        assert_eq!(s[1].now_at(8.0), Some(11.0));
        assert!(s[1].now_at(6.995).is_some_and(|t| (t - 9.995).abs() < 1e-9), "a hit just before the split goes with what it begins");
        assert_eq!((s[0].now_at(6.995), s[2].now_at(3.0)), (None, Some(30.5)));
    }

    #[test]
    fn what_was_not_read_is_said() {
        let was = [piece(1, 2.0, 2.0, 1.0, 1.0)];
        let s = follow(&was, &[piece(1, 1.5, 3.0, 0.5, 1.0), Piece { file: 8, ..piece(9, 8.0, 1.0, 0.0, 1.0) }]);
        assert_eq!(s.iter().map(|s| s.was).collect::<Vec<_>>(), [None, Some(2.0), None, None]);
        assert!((unread(&s) - 2.0).abs() < 1e-9);
    }

    #[test]
    fn a_mic_moved_alone_is_apart() {
        let was = [piece(1, 0.0, 10.0, 0.0, 1.0)];
        let (still, moved) = (follow(&was, &was), follow(&was, &[piece(1, 0.001, 10.0, 0.0, 1.0)]));
        assert!(apart(&moved, &still) && !apart(&moved, &moved) && !apart(&still, &still));
    }
}
