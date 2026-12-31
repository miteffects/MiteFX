//! Which mic is which: said by hand, or read from its track's name.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Role {
    /// By the track's name.
    #[default]
    Auto,
    Reference,
    Kick,
    Snare,
    Tom1,
    Tom2,
    Tom3,
    Tom4,
    Other,
    Leave,
}

/// The list the editor offers, in order.
pub const ROLES: [Role; 10] = [Role::Auto, Role::Reference, Role::Kick, Role::Snare, Role::Tom1, Role::Tom2, Role::Tom3, Role::Tom4, Role::Other, Role::Leave];
pub const ROLE_NAMES: &[&str] = &["By its name", "Reference", "Kick", "Snare", "Tom 1", "Tom 2", "Tom 3", "Tom 4", "Other", "Leave alone"];

/// What a mic turned out to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Is {
    Reference,
    /// A close mic of this drum: mics with one name are on one drum.
    Close(String),
    Leave,
}

impl Is {
    /// The order a kit is listed in: the reference, kick, snare, the toms from high to floor.
    pub fn order(&self) -> (u8, &str) {
        match self {
            Self::Reference => (0, ""),
            Self::Close(d) => (match d.as_str() { "Kick" => 1, "Snare" => 2, "Other" => 5, d if d.starts_with("Floor") => 4, _ => 3 }, d),
            Self::Leave => (6, ""),
        }
    }

    /// The close mic of one drum.
    pub fn is_drum(&self) -> bool {
        matches!(self, Self::Close(d) if d != "Other")
    }

    /// A tom's close mic: struck now and then, silent in between.
    pub fn is_tom(&self) -> bool {
        matches!(self, Self::Close(d) if d.starts_with("Tom") || d.starts_with("Floor"))
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Reference => "Reference",
            Self::Close(d) => d,
            Self::Leave => "Leave alone",
        }
    }
}

#[derive(Debug, PartialEq)]
enum Guess {
    Close(String),
    /// The one mic in the middle of the overheads.
    Middle,
    Overhead,
    Unknown,
}

/// A name's words, lower case, digits apart: "OHL_Rack2" → ohl, rack, 2.
fn words(name: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut last = ' ';
    for c in name.to_lowercase().chars() {
        if c.is_alphanumeric() {
            match out.last_mut() {
                Some(w) if last.is_alphanumeric() && last.is_ascii_digit() == c.is_ascii_digit() => w.push(c),
                _ => out.push(c.to_string()),
            }
        }
        last = c;
    }
    out
}

fn guess(name: &str) -> Guess {
    let w = words(name);
    let is = |list: &[&str]| w.iter().any(|x| list.contains(&x.as_str()));
    let starts = |s: &str| w.iter().any(|x| x.starts_with(s));
    if starts("kick") || is(&["kik", "bd", "bassdrum"]) {
        return Guess::Close("Kick".into());
    }
    if starts("snare") || is(&["snr", "sn", "sd"]) {
        return Guess::Close("Snare".into());
    }
    // (The number after the drum's word: "07 Tom 1" is the first tom, not the seventh.)
    let number = |x: &&String| x.starts_with(|c: char| c.is_ascii_digit());
    let word = w.iter().position(|x| ["tom", "rack", "floor"].iter().any(|s| x.starts_with(s))).unwrap_or(0);
    let digit = w[word.min(w.len())..].iter().find(number).or_else(|| w.iter().find(number)).map(|d| format!(" {d}")).unwrap_or_default();
    if starts("floor") {
        return Guess::Close(format!("Floor tom{digit}"));
    }
    if starts("tom") || starts("rack") {
        let which = if !digit.is_empty() { digit } else if is(&["hi", "high", "small"]) { " high".into() } else if is(&["mid", "middle"]) { " mid".into() } else if is(&["lo", "low", "big"]) { " low".into() } else { String::new() };
        return Guess::Close(format!("Tom{which}"));
    }
    if is(&["oh", "ohs", "ohl", "ohr", "ohc", "ohm"]) || starts("overhead") {
        return if is(&["side", "sides"]) {
            Guess::Unknown
        } else if is(&["ohc", "ohm", "c", "m", "mid", "mono", "center", "centre", "middle"]) {
            Guess::Middle
        } else {
            Guess::Overhead
        };
    }
    Guess::Unknown
}

/// What every mic is, all of them known: with a reference picked by hand, or a mic in the middle
/// of the overheads, the overheads' other mics are left alone (they may be a mid-side pair's
/// side, which must never be a reference). What no name tells is left alone.
pub fn resolve(mics: &[(Role, String)]) -> Vec<Is> {
    let guesses: Vec<Guess> = mics.iter().map(|(_, n)| guess(n)).collect();
    let by_hand = mics.iter().any(|(r, _)| *r == Role::Reference);
    let middle = !by_hand && mics.iter().zip(&guesses).any(|((r, _), g)| *r == Role::Auto && *g == Guess::Middle);
    let close = |d: &str| Is::Close(d.to_owned());
    mics.iter().zip(guesses).map(|((role, _), g)| match role {
        Role::Reference => Is::Reference,
        Role::Kick => close("Kick"),
        Role::Snare => close("Snare"),
        Role::Tom1 => close("Tom 1"),
        Role::Tom2 => close("Tom 2"),
        Role::Tom3 => close("Tom 3"),
        Role::Tom4 => close("Tom 4"),
        Role::Other => close("Other"),
        Role::Leave => Is::Leave,
        Role::Auto => match g {
            Guess::Close(d) => Is::Close(d),
            Guess::Middle if middle => Is::Reference,
            Guess::Overhead if !middle && !by_hand => Is::Reference,
            _ => Is::Leave,
        },
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auto(names: &[&str]) -> Vec<String> {
        resolve(&names.iter().map(|n| (Role::Auto, (*n).to_owned())).collect::<Vec<_>>()).iter().map(|i| i.label().to_owned()).collect()
    }

    #[test]
    fn names_say_what_a_mic_is() {
        assert_eq!(auto(&["KICK IN", "KICK SUB", "SNARE TOP", "SNARE SIDE", "RACK 1", "Rack2", "FLOOR", "OH L", "OH R", "OH C", "OH SIDE", "Room L", "BASS"]),
            ["Kick", "Kick", "Snare", "Snare", "Tom 1", "Tom 2", "Floor tom", "Leave alone", "Leave alone", "Reference", "Leave alone", "Leave alone", "Leave alone"]);
        assert_eq!(auto(&["OH", "07 Tom 1", "e609 RACK 2", "09-Floor", "10 Floor 2", "Tom", ""]), ["Reference", "Tom 1", "Tom 2", "Floor tom 09", "Floor tom 2", "Tom", "Leave alone"], "tracks with a number of their own");
        assert_eq!(auto(&["OH L", "OH R", "sn_top"]), ["Reference", "Reference", "Snare"], "a plain pair");
    }

    #[test]
    fn a_reference_by_hand_is_the_only_one() {
        let is = resolve(&[(Role::Reference, "Hat".into()), (Role::Auto, "OH C".into()), (Role::Auto, "OH L".into())]);
        assert_eq!(is, [Is::Reference, Is::Leave, Is::Leave]);
    }
}
