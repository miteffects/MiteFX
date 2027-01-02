//! What a track is, by its name.

/// What a track carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Part {
    Kick,
    Snare,
    Tom,
    Hat,
    Overhead,
    DrumRoom,
    Percussion,
    Bass,
    /// Rhythm guitars, and guitars nothing more is known of.
    Guitar,
    Lead,
    Acoustic,
    Keys,
    Vocal,
    Backing,
}

impl Part {
    pub const ALL: [Part; 14] = [Part::Kick, Part::Snare, Part::Tom, Part::Hat, Part::Overhead, Part::DrumRoom, Part::Percussion, Part::Bass, Part::Guitar, Part::Lead, Part::Acoustic, Part::Keys, Part::Vocal, Part::Backing];

    /// What it is called in a window and in a saved state (frozen).
    pub fn name(self) -> &'static str {
        match self {
            Part::Kick => "Kick",
            Part::Snare => "Snare",
            Part::Tom => "Tom",
            Part::Hat => "Hat, ride",
            Part::Overhead => "Overhead",
            Part::DrumRoom => "Drum room",
            Part::Percussion => "Percussion",
            Part::Bass => "Bass",
            Part::Guitar => "Guitar",
            Part::Lead => "Lead guitar",
            Part::Acoustic => "Acoustic guitar",
            Part::Keys => "Keys",
            Part::Vocal => "Vocal",
            Part::Backing => "Backing vocal",
        }
    }
}

/// Which microphone or side of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mic {
    In,
    Out,
    Sub,
    Top,
    Bottom,
    Side,
    Left,
    Right,
    Centre,
    Direct,
    Amp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Guess {
    pub part: Part,
    pub mic: Option<Mic>,
    /// The name itself says it. Otherwise it is the folder's word, or a word that can mean
    /// something else: to be asked about.
    pub sure: bool,
}

/// Words that name a part, in English and Croatian. `true`: it means nothing else in a session.
const PARTS: &[(&str, Part, bool)] = &[
    ("kick", Part::Kick, true), ("kik", Part::Kick, true), ("bd", Part::Kick, true), ("bassdrum", Part::Kick, true), ("kd", Part::Kick, true), ("bas bubanj", Part::Kick, true), ("bass drum", Part::Kick, true),
    ("snare", Part::Snare, true), ("sn", Part::Snare, true), ("snr", Part::Snare, true), ("sd", Part::Snare, true), ("dobos", Part::Snare, true),
    ("tom", Part::Tom, true), ("toms", Part::Tom, true), ("rack", Part::Tom, false), ("floor", Part::Tom, false), ("ft", Part::Tom, false), ("rt", Part::Tom, false), ("tomovi", Part::Tom, true),
    ("hh", Part::Hat, true), ("hat", Part::Hat, true), ("hats", Part::Hat, true), ("hihat", Part::Hat, true), ("ride", Part::Hat, true), ("fus", Part::Hat, true),
    ("oh", Part::Overhead, true), ("ohs", Part::Overhead, true), ("overhead", Part::Overhead, true), ("overheads", Part::Overhead, true), ("cymbals", Part::Overhead, true), ("over head", Part::Overhead, true), ("cinele", Part::Overhead, true),
    ("room", Part::DrumRoom, false), ("rooms", Part::DrumRoom, false), ("rm", Part::DrumRoom, false), ("amb", Part::DrumRoom, false), ("ambience", Part::DrumRoom, false),
    ("perc", Part::Percussion, true), ("percussion", Part::Percussion, true), ("shaker", Part::Percussion, true), ("tambourine", Part::Percussion, true), ("tamb", Part::Percussion, true), ("cowbell", Part::Percussion, true), ("clap", Part::Percussion, true), ("claps", Part::Percussion, true), ("conga", Part::Percussion, true), ("bongo", Part::Percussion, true), ("udaraljke", Part::Percussion, true),
    ("bass", Part::Bass, true), ("bas", Part::Bass, true),
    ("gtr", Part::Guitar, true), ("gtrs", Part::Guitar, true), ("guitar", Part::Guitar, true), ("guitars", Part::Guitar, true), ("git", Part::Guitar, true), ("gitara", Part::Guitar, true), ("gitare", Part::Guitar, true), ("g", Part::Guitar, false), ("rhythm", Part::Guitar, false), ("rhy", Part::Guitar, false), ("rtm", Part::Guitar, false), ("ritam", Part::Guitar, false), ("riff", Part::Guitar, false),
    ("solo", Part::Lead, false), ("licks", Part::Lead, false), ("melo", Part::Lead, false), ("melody", Part::Lead, false),
    ("acoustic", Part::Acoustic, false), ("acc", Part::Acoustic, false), ("akusticna", Part::Acoustic, true), ("ac gtr", Part::Acoustic, true), ("acoustic guitar", Part::Acoustic, true),
    ("keys", Part::Keys, true), ("piano", Part::Keys, true), ("klavir", Part::Keys, true), ("rhodes", Part::Keys, true), ("wurli", Part::Keys, true), ("organ", Part::Keys, true), ("orgulje", Part::Keys, true), ("hammond", Part::Keys, true), ("synth", Part::Keys, true), ("pad", Part::Keys, false), ("strings", Part::Keys, false), ("klavijature", Part::Keys, true),
    ("vox", Part::Vocal, true), ("vocal", Part::Vocal, true), ("vocals", Part::Vocal, true), ("voc", Part::Vocal, true), ("lv", Part::Vocal, true), ("ld vox", Part::Vocal, true), ("vokal", Part::Vocal, true), ("vokali", Part::Vocal, true), ("glas", Part::Vocal, true), ("lead vox", Part::Vocal, true), ("lead vocal", Part::Vocal, true), ("lead voc", Part::Vocal, true),
    ("bv", Part::Backing, true), ("bvs", Part::Backing, true), ("bgv", Part::Backing, true), ("bgvs", Part::Backing, true), ("backing", Part::Backing, true), ("back vox", Part::Backing, true), ("harmony", Part::Backing, false), ("harm", Part::Backing, false), ("choir", Part::Backing, true), ("gang", Part::Backing, false), ("back", Part::Backing, false), ("double", Part::Backing, false), ("dbl", Part::Backing, false), ("prateci", Part::Backing, true),
];

const MICS: &[(&str, Mic)] = &[
    ("in", Mic::In), ("inside", Mic::In), ("out", Mic::Out), ("outside", Mic::Out), ("sub", Mic::Sub), ("top", Mic::Top), ("tp", Mic::Top), ("up", Mic::Top), ("bot", Mic::Bottom), ("btm", Mic::Bottom), ("bottom", Mic::Bottom), ("bt", Mic::Bottom), ("under", Mic::Bottom),
    ("side", Mic::Side), ("l", Mic::Left), ("left", Mic::Left), ("r", Mic::Right), ("right", Mic::Right), ("c", Mic::Centre), ("mono", Mic::Centre), ("mid", Mic::Centre), ("centre", Mic::Centre), ("center", Mic::Centre), ("di", Mic::Direct), ("amp", Mic::Amp), ("cab", Mic::Amp), ("mic", Mic::Amp),
];

/// Lower case, without accents, split where letters meet anything else: "GTR_L2" is "gtr l 2".
fn words(name: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut last = ' ';
    for c in name.chars() {
        let plain = match c.to_lowercase().next().unwrap_or(c) {
            'č' | 'ć' => 'c',
            'š' => 's',
            'ž' => 'z',
            'đ' => 'd',
            c => c,
        };
        if plain.is_alphanumeric() {
            // "SnareTop": a capital after a small letter begins a word.
            let hump = c.is_uppercase() && last.is_lowercase();
            if !last.is_alphanumeric() || last.is_numeric() != c.is_numeric() || hump || out.is_empty() {
                out.push(String::new());
            }
            if let Some(w) = out.last_mut() {
                w.push(plain);
            }
        }
        last = c;
    }
    out
}

/// The part a name speaks of: a surer word before an unsure one, then the one of more words
/// ("bass drum" is no bass), then the first.
fn part(words: &[String]) -> Option<(Part, bool)> {
    let found = |phrase: &str| {
        let p: Vec<&str> = phrase.split(' ').collect();
        words.windows(p.len()).position(|w| w.iter().zip(&p).all(|(a, b)| a == b)).map(|at| (p.len(), at))
    };
    PARTS
        .iter()
        .filter_map(|(w, part, sure)| found(w).map(|(len, at)| ((*sure, len, std::cmp::Reverse(at)), (*part, *sure))))
        .max_by_key(|(rank, _)| *rank)
        .map(|(_, p)| p)
}

fn group(p: Part) -> u8 {
    match p {
        Part::Kick | Part::Snare | Part::Tom | Part::Hat | Part::Overhead | Part::DrumRoom | Part::Percussion => 0,
        Part::Bass => 1,
        Part::Guitar | Part::Lead | Part::Acoustic => 2,
        Part::Keys => 3,
        Part::Vocal | Part::Backing => 4,
    }
}

/// What a track called `name` is, in folders called `folders` (the nearest first). `None`: no word
/// of it says.
pub fn recognise(name: &str, folders: &[&str]) -> Option<Guess> {
    let own = words(name);
    let mic = own.iter().find_map(|w| MICS.iter().find(|(m, _)| m == w)).map(|(_, m)| *m);
    let said = part(&own);
    let around = folders.iter().find_map(|f| {
        let w = words(f);
        // A folder of drums does not say which drum.
        part(&w)
    });
    let (part, sure) = match (said, around) {
        // "Lead" and "double" are a guitar's or a voice's: the folder decides.
        (None, around) if own.iter().any(|w| w == "lead" || w == "ld") => match around.map(|(p, _)| group(p)) {
            Some(4) => (Part::Vocal, true),
            Some(2) => (Part::Lead, true),
            _ => (Part::Vocal, false),
        },
        (Some((Part::Guitar, true)), _) if own.iter().any(|w| ["lead", "ld", "solo"].contains(&w.as_str())) => (Part::Lead, true),
        (Some((Part::Guitar, true)), _) if own.iter().any(|w| ["acoustic", "acc", "ac"].contains(&w.as_str())) => (Part::Acoustic, true),
        (Some((p, true)), _) => {
            let backing = p == Part::Vocal && own.iter().any(|w| ["back", "harmony", "harm", "double", "dbl", "gang"].contains(&w.as_str()));
            (if backing { Part::Backing } else { p }, true)
        }
        // An unsure word its folder agrees with is sure; one it contradicts gives way.
        (Some((p, false)), Some((f, _))) if group(p) == group(f) => (p, true),
        (Some((_, false)), Some((f, true))) => (f, false),
        (Some((p, false)), _) => (p, false),
        (None, Some((f, _))) => (f, false),
        (None, None) => return None,
    };
    Some(Guess { part, mic, sure })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is(name: &str, folders: &[&str], part: Part, mic: Option<Mic>, sure: bool) {
        assert_eq!(recognise(name, folders), Some(Guess { part, mic, sure }), "{name:?} in {folders:?}");
    }

    #[test]
    fn the_names_studios_use() {
        use {Mic::*, Part::*};
        for (name, part, mic) in [
            ("KICK IN", Kick, Some(In)), ("Kick_Out", Kick, Some(Out)), ("BD sub", Kick, Some(Sub)), ("Bass Drum", Kick, None), ("01-KickIn_01", Kick, Some(In)),
            ("SN Top", Snare, Some(Top)), ("SnareBtm", Snare, Some(Bottom)), ("SNARE SIDE", Snare, Some(Side)), ("Doboš", Snare, None),
            ("Tom 1", Tom, None), ("Floor Tom", Tom, None), ("HH", Hat, None), ("Ride", Hat, None),
            ("OH L", Overhead, Some(Left)), ("Overhead_R", Overhead, Some(Right)), ("OH C", Overhead, Some(Centre)),
            ("Bass DI", Bass, Some(Direct)), ("BASS AMP", Bass, Some(Amp)), ("Bas", Bass, None),
            ("GTR L", Guitar, Some(Left)), ("Gtr2", Guitar, None), ("Lead Gtr", Lead, None), ("Guitar Solo", Lead, None), ("Acoustic Guitar", Acoustic, None), ("Acoustic Gtr 2", Acoustic, None), ("GTR acc", Acoustic, None),
            ("Hammond", Keys, None), ("Lead Vox", Vocal, None), ("vox 2", Vocal, None), ("Glas", Vocal, None), ("BGV 3", Backing, None), ("vox double", Backing, None),
        ] {
            is(name, &[], part, mic, true);
        }
    }

    #[test]
    fn a_folder_says_what_a_name_does_not() {
        use Part::*;
        is("Mark ritam 1", &["GITARE"], Guitar, None, true);
        is("Mark solo", &["Guitars"], Lead, None, true);
        is("RACK 1", &["TOMS", "DRUMS"], Tom, None, true);
        is("Mark", &["GITARE"], Guitar, None, false);
        is("Mark BACK", &["VOKALI"], Backing, None, true);
        is("Lead", &["Vocals"], Vocal, None, true);
        is("Lead", &["Guitars"], Lead, None, true);
    }

    #[test]
    fn what_could_be_something_else_is_asked_about() {
        use Part::*;
        is("Solo", &[], Lead, None, false);
        is("Room", &[], DrumRoom, None, false);
        is("Lead", &[], Vocal, None, false);
        is("Floor", &["Guitars"], Guitar, None, false);
        for name in ["Audio 7", "", "Mark", "click"] {
            assert_eq!(recognise(name, &[]), None, "{name:?}");
        }
    }
}
