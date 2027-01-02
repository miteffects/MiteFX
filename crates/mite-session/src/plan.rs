//! What a session still needs: folders around its drums, a bus for every other instrument, and the
//! sends beside them. It only adds.
//! A track that already sits in a folder stays there, with everything on it.

use crate::names::{Guess, Part};

/// A track as the project has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub name: String,
    /// The folder it is in, as a place in the list.
    pub folder: Option<usize>,
    /// It holds other tracks.
    pub is_folder: bool,
    /// It has receives: an effect return.
    pub is_return: bool,
    /// What it is, once confirmed (`None`: leave it alone).
    pub is: Option<Guess>,
    /// Mite Kit is on it.
    pub has_kit: bool,
    /// What its effects are called.
    pub effects: Vec<String>,
}

/// A track that will be there: an old one, or a new one (its place in [`Plan::new`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Old(usize),
    New(usize),
}

/// The effects on a new track, first to last. Their settings come from the sound. None that has to
/// delay it (a limiter): the mix is set up while the band still records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chain {
    /// One drum's microphones together.
    Drum,
    /// All drums but the cymbals.
    Drums,
    Overheads,
    /// Parallel: crushed, beside the drums.
    Fat,
    /// Reverbs, all wet: the room around the drums, and the tail behind them.
    Short,
    Long,
    /// One instrument's tracks together, and the same for voices.
    Band,
    Voice,
    /// What lies beside them: a driven copy of the bass, the guitars' and the keys' rooms and echoes,
    /// and all that goes with a voice.
    BassFat,
    GtrVerb,
    GtrDelay,
    KeysVerb,
    VoxFat,
    VoxDouble,
    VoxVerb,
    VoxDelay,
}

/// What is mixed as one: who has nothing in common but the master.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Family {
    Drums,
    Bass,
    Guitars,
    Keys,
    Vocals,
}

impl Family {
    pub fn of(part: Part) -> Self {
        match part {
            Part::Kick | Part::Snare | Part::Tom | Part::Hat | Part::Overhead | Part::DrumRoom | Part::Percussion => Family::Drums,
            Part::Bass => Family::Bass,
            Part::Guitar | Part::Lead | Part::Acoustic => Family::Guitars,
            Part::Keys => Family::Keys,
            Part::Vocal | Part::Backing => Family::Vocals,
        }
    }

    /// Words by which a return says whose it is.
    fn words(self) -> &'static [&'static str] {
        match self {
            Family::Drums => &["drums", "drum", "bubnjevi", "kit"],
            Family::Bass => &["bass", "bas"],
            Family::Guitars => &["g", "gtr", "gtrs", "git", "guitar", "guitars", "gitara", "gitare"],
            Family::Keys => &["keys", "piano", "klavir", "klavijature", "organ"],
            Family::Vocals => &["vox", "voc", "vocal", "vocals", "vokal", "vokali", "glas", "bv", "bgv"],
        }
    }
}

impl Chain {
    pub fn effects(self) -> &'static [&'static str] {
        match self {
            Chain::Drum => &["Mite Shape", "Mite EQ", "Mite Comp", "Mite Sat"],
            Chain::Drums => &["Mite Comp", "Mite EQ", "Mite Sat"],
            Chain::Overheads => &["Mite Shape", "Mite EQ", "Mite Comp", "Mite Sat"],
            Chain::Fat | Chain::BassFat | Chain::Band => &["Mite EQ", "Mite Comp", "Mite Sat"],
            Chain::Short | Chain::Long | Chain::GtrVerb | Chain::KeysVerb | Chain::VoxVerb => &["Mite Verb"],
            // (The saturation of a voice is beside it, on VOX FAT.)
            Chain::Voice => &["Mite DeEss", "Mite EQ", "Mite Comp"],
            Chain::VoxFat => &["Mite DeEss", "Mite EQ", "Mite Comp", "Mite Sat"],
            Chain::VoxDouble => &["Mite Double", "Mite EQ"],
            Chain::GtrDelay | Chain::VoxDelay => &["Mite Delay"],
        }
    }

    /// Whether it holds an instrument, with a page of macros of its own.
    pub fn is_bus(self) -> bool {
        matches!(self, Chain::Drum | Chain::Overheads | Chain::Band | Chain::Voice)
    }

    /// Whether it is a return that others are sent to.
    pub fn is_beside(self) -> bool {
        BESIDE.iter().any(|b| b.2 == self)
    }
}

/// Every instrument beside the drums: what its bus is called, and its chain.
pub const BAND: [(Part, &str, Chain); 7] = [
    (Part::Bass, "BASS", Chain::Band),
    (Part::Guitar, "GTR", Chain::Band),
    (Part::Lead, "LEAD GTR", Chain::Band),
    (Part::Acoustic, "ACOUSTIC", Chain::Band),
    (Part::Keys, "KEYS", Chain::Band),
    (Part::Vocal, "VOX", Chain::Voice),
    (Part::Backing, "BV", Chain::Voice),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTrack {
    pub name: &'static str,
    pub chain: Chain,
    pub folder: Option<Place>,
    /// Old tracks that move into it, in their order.
    pub holds: Vec<usize>,
}

impl NewTrack {
    /// The instrument whose bus it is, by its name.
    pub fn part(&self) -> Option<Part> {
        match self.name {
            "KICK" => Some(Part::Kick),
            "SNARE" => Some(Part::Snare),
            "TOMS" => Some(Part::Tom),
            "OH" => Some(Part::Overhead),
            name => BAND.iter().find(|b| b.1 == name).map(|b| b.0),
        }
    }

    pub fn family(&self) -> Family {
        BESIDE.iter().find(|b| b.2 == self.chain).map(|b| b.3).or(self.part().map(Family::of)).unwrap_or(Family::Drums)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Send {
    pub from: Place,
    pub to: Place,
    /// A place to start from, until it is measured.
    pub db: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub new: Vec<NewTrack>,
    pub sends: Vec<Send>,
    /// Old tracks that get Mite Kit before anything else: a kit's microphones, to be lined up.
    pub kit: Vec<usize>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.new.is_empty() && self.kit.is_empty()
    }

    fn add(&mut self, name: &'static str, chain: Chain, folder: Option<Place>, holds: Vec<usize>) -> Place {
        self.new.push(NewTrack { name, chain, folder, holds });
        Place::New(self.new.len() - 1)
    }
}

/// The returns: what each is called, what else it may be called, what it is and whose.
const BESIDE: [(&str, &[&str], Chain, Family); 11] = [
    ("DRUM FAT", &["fat", "smash", "crush", "parallel"], Chain::Fat, Family::Drums),
    ("DRUM SHORT", &["short", "room", "ambience"], Chain::Short, Family::Drums),
    ("DRUM LONG", &["long", "hall", "plate", "chamber", "verb", "reverb"], Chain::Long, Family::Drums),
    ("BASS FAT", &["fat", "smash", "crush", "parallel", "grit", "dirt", "dist"], Chain::BassFat, Family::Bass),
    ("GTR VERB", &["verb", "reverb", "hall", "plate", "room", "long"], Chain::GtrVerb, Family::Guitars),
    ("GTR DELAY", &["delay", "echo"], Chain::GtrDelay, Family::Guitars),
    ("KEYS VERB", &["verb", "reverb", "hall", "plate", "room", "long"], Chain::KeysVerb, Family::Keys),
    ("VOX FAT", &["fat", "smash", "crush", "parallel"], Chain::VoxFat, Family::Vocals),
    ("VOX DOUBLE", &["double", "doubler", "dbl", "wide"], Chain::VoxDouble, Family::Vocals),
    ("VOX VERB", &["verb", "reverb", "hall", "plate", "room", "long"], Chain::VoxVerb, Family::Vocals),
    ("VOX DELAY", &["delay", "echo"], Chain::VoxDelay, Family::Vocals),
];

fn is_of(t: &Track, family: Family) -> bool {
    t.name.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|w| family.words().contains(&w))
}

fn is_drums(t: &Track) -> bool {
    is_of(t, Family::Drums)
}

/// The session's return of this kind.
pub fn beside(tracks: &[Track], chain: Chain) -> Option<usize> {
    let (_, words, _, family) = BESIDE.iter().find(|b| b.2 == chain)?;
    tracks.iter().position(|t| t.is_return && is_of(t, *family) && words.iter().any(|w| t.name.to_lowercase().contains(w)))
}

/// A send that is there to be turned up, and silent until then, dB.
pub const CLOSED: i32 = -150;

/// How loud a part goes to a return, dB; `None`: not at all. (A kick in a long reverb is mud, and so
/// are cymbals. The drums' as the user had them on a real kit, 2027-01-02, the toms as far under the
/// snare as before.)
fn send_db(from: Part, to: Chain) -> Option<i32> {
    if BESIDE.iter().all(|b| b.2 != to || b.3 != Family::of(from)) {
        return None;
    }
    Some(match (from, to) {
        (Part::Kick | Part::Overhead, Chain::Long) => return None,
        (Part::Overhead, _) => CLOSED,
        (Part::Kick | Part::Snare, Chain::Fat) => 1,
        (Part::Kick, _) => -5,
        // Rhythm guitars are wide and dry: their echo waits.
        (Part::Guitar | Part::Acoustic, Chain::GtrDelay) => CLOSED,
        (Part::Guitar, _) => -12,
        (Part::Lead, Chain::GtrDelay) => -10,
        (Part::Lead, _) => -6,
        (Part::Acoustic, _) => -9,
        (Part::Bass, _) => 0,
        (Part::Keys, _) => -8,
        (Part::Vocal, Chain::VoxFat) => 0,
        (Part::Vocal, Chain::VoxDouble) => -12,
        (Part::Vocal, Chain::VoxDelay) => -14,
        (Part::Vocal, _) => -8,
        // (Backing vocals are doubled as they are sung.)
        (Part::Backing, Chain::VoxDouble | Chain::VoxDelay) => CLOSED,
        (Part::Backing, Chain::VoxFat) => -6,
        (Part::Backing, _) => -4,
        _ => -2,
    })
}

/// What an earlier build made, as the plan it would be now, and the track each of its new ones is.
/// A track counts by its name and by having the effects of its chain that were always there, and
/// only beside the return its kind always has (DRUM FAT and its like): a bus somebody made by hand is
/// theirs.
pub fn built(tracks: &[Track]) -> Option<(Plan, Vec<usize>)> {
    let drums = [("DRUMS", Chain::Drums), ("KICK", Chain::Drum), ("SNARE", Chain::Drum), ("TOMS", Chain::Drum), ("OH", Chain::Overheads), ("DRUM FAT", Chain::Fat), ("DRUM SHORT", Chain::Short), ("DRUM ROOM", Chain::Short), ("DRUM LONG", Chain::Long)];
    let band = BAND.iter().map(|b| (b.1, b.2)).chain(BESIDE.iter().filter(|b| b.3 != Family::Drums).map(|b| (b.0, b.2)));
    let mut ours: Vec<(usize, &'static str, Chain)> = Vec::new();
    for (name, chain) in drums.into_iter().chain(band) {
        // (The EQ of the single drums came later, and so did what saturates FAT, and what shapes and
        // saturates the overheads.)
        let has = |t: &Track| chain.effects().iter().filter(|e| !matches!((chain, **e), (Chain::Drum, "Mite EQ") | (Chain::Fat | Chain::Overheads, "Mite Sat") | (Chain::Overheads, "Mite Shape"))).all(|e| t.effects.iter().any(|h| h.contains(e)));
        if let Some(i) = tracks.iter().position(|t| t.name == name && has(t) && (t.is_folder || !matches!(chain, Chain::Band | Chain::Voice))).filter(|_| ours.iter().all(|o| o.2.is_bus() || o.2 != chain)) {
            ours.push((i, name, chain));
        }
    }
    let family = |name: &'static str, chain| NewTrack { name, chain, folder: None, holds: Vec::new() }.family();
    let sure: Vec<Family> = ours.iter().filter(|o| matches!(o.2, Chain::Fat | Chain::BassFat | Chain::GtrVerb | Chain::KeysVerb | Chain::VoxFat)).map(|o| family(o.1, o.2)).collect();
    ours.retain(|o| sure.contains(&family(o.1, o.2)));
    if ours.is_empty() {
        return None;
    }
    let place = |i: usize| ours.iter().position(|o| o.0 == i).map(Place::New);
    // The nearest of them around a track.
    let around = |i: usize| std::iter::successors(tracks[i].folder, |f| tracks[*f].folder).find_map(place);
    let mut plan = Plan::default();
    for (k, &(i, name, chain)) in ours.iter().enumerate() {
        let holds = (0..tracks.len()).filter(|&j| !tracks[j].is_folder && !tracks[j].is_return && place(j).is_none() && around(j) == Some(Place::New(k))).collect();
        plan.new.push(NewTrack { name, chain, folder: around(i), holds });
    }
    for (k, to) in ours.iter().enumerate().filter(|o| o.1 .2.is_beside()) {
        for j in 0..ours.len() {
            if let Some(db) = plan.new[j].part().and_then(|p| send_db(p, to.2)) {
                plan.sends.push(Send { from: Place::New(j), to: Place::New(k), db });
            }
        }
    }
    Some((plan, ours.iter().map(|o| o.0).collect()))
}

/// All of a session: its drums, then each other instrument.
pub fn plan(tracks: &[Track]) -> Plan {
    let mut plan = drums(tracks);
    band(tracks, &mut plan);
    plan
}

/// Sources of `p` that are in no folder: the others are where somebody wanted them.
fn loose(tracks: &[Track], p: Part) -> Vec<usize> {
    (0..tracks.len()).filter(|&i| !tracks[i].is_folder && !tracks[i].is_return && tracks[i].folder.is_none() && tracks[i].is.is_some_and(|g| g.part == p)).collect()
}

/// A bus for each instrument that has none, and for the new ones the returns of their kind. An
/// instrument that already has a folder was mixed by hand: nothing is added to it.
fn band(tracks: &[Track], plan: &mut Plan) {
    for family in [Family::Bass, Family::Guitars, Family::Keys, Family::Vocals] {
        let mut feed = Vec::new();
        for (part, name, chain) in BAND.into_iter().filter(|b| Family::of(b.0) == family) {
            let there = tracks.iter().any(|t| t.is_folder && !t.is_return && t.is.is_some_and(|g| g.part == part));
            let holds = loose(tracks, part);
            if !there && !holds.is_empty() {
                feed.push((part, plan.add(name, chain, None, holds)));
            }
        }
        for (name, _, chain, _) in BESIDE.iter().filter(|b| b.3 == family && !feed.is_empty()) {
            let to = beside(tracks, *chain).map_or_else(|| plan.add(name, *chain, None, Vec::new()), Place::Old);
            plan.sends.extend(feed.iter().filter_map(|&(p, from)| Some(Send { from, to, db: send_db(p, *chain)? })));
        }
    }
}

/// The drums of a session: a bus each for kick, snare and toms in one for the drums, the overheads
/// beside it (so that what crushes the drums leaves the cymbals alone), and from the three buses
/// a send to FAT and to the short and the long reverb.
fn drums(tracks: &[Track]) -> Plan {
    let mut plan = Plan::default();
    let part = |t: &Track| t.is.map(|g| g.part).filter(|_| !t.is_return);
    let old_bus = |name: &dyn Fn(&Track) -> bool| tracks.iter().position(|t| t.is_folder && !t.is_return && name(t));
    let loose = |p| loose(tracks, p);

    let buses = [(Part::Kick, "KICK"), (Part::Snare, "SNARE"), (Part::Tom, "TOMS")];
    let wanted: Vec<_> = buses.iter().map(|&(p, name)| (p, name, old_bus(&|t| part(t) == Some(p)), loose(p))).collect();
    if wanted.iter().all(|(_, _, old, loose)| old.is_none() && loose.is_empty()) {
        return plan;
    }
    // (There is nothing to line up with but the overheads.)
    let mics: Vec<(usize, Part)> = (0..tracks.len()).filter(|&i| !tracks[i].is_folder).filter_map(|i| Some((i, part(&tracks[i])?))).filter(|m| matches!(m.1, Part::Kick | Part::Snare | Part::Tom | Part::Overhead)).collect();
    if [true, false].iter().all(|o| mics.iter().any(|m| (m.1 == Part::Overhead) == *o)) {
        plan.kit = mics.iter().map(|m| m.0).filter(|&i| !tracks[i].has_kit).collect();
    }
    let drums = match old_bus(&is_drums) {
        Some(i) => Place::Old(i),
        None => plan.add("DRUMS", Chain::Drums, None, Vec::new()),
    };
    let mut feed = Vec::new();
    for (p, name, old, loose) in wanted {
        match old {
            Some(i) => feed.push((p, Place::Old(i))),
            None if !loose.is_empty() => feed.push((p, plan.add(name, Chain::Drum, Some(drums), loose))),
            None => {}
        }
    }
    // Hats, rooms and percussion need no bus of their own.
    let others: Vec<usize> = [Part::Hat, Part::DrumRoom, Part::Percussion].into_iter().flat_map(loose).collect();
    if let Place::New(d) = drums {
        plan.new[d].holds = others;
    }
    let overheads = loose(Part::Overhead);
    match old_bus(&|t| part(t) == Some(Part::Overhead)) {
        Some(i) => feed.push((Part::Overhead, Place::Old(i))),
        None if !overheads.is_empty() => feed.push((Part::Overhead, plan.add("OH", Chain::Overheads, None, overheads))),
        None => {}
    }
    for (name, _, chain, _) in BESIDE.into_iter().filter(|b| b.3 == Family::Drums) {
        let feed: Vec<_> = feed.iter().filter_map(|&(p, from)| Some((p, from, send_db(p, chain)?))).collect();
        if feed.iter().all(|f| f.0 == Part::Overhead) {
            continue;
        }
        if beside(tracks, chain).is_none() {
            let to = plan.add(name, chain, None, Vec::new());
            plan.sends.extend(feed.iter().map(|&(_, from, db)| Send { from, to, db }));
        }
    }
    plan
}

/// Every track top to bottom once `plan` is carried out, with how deep it is in folders. What is
/// new comes together where the first of its sources was, or after the drums that were there.
pub fn arrange(tracks: &[Track], plan: &Plan) -> Vec<(Place, usize)> {
    let moved = |i: usize| plan.new.iter().any(|n| n.holds.contains(&i));
    let root = |mut i: usize| {
        while let Some(f) = tracks[i].folder {
            i = f;
        }
        i
    };
    // The last root that is there already and feeds something new, or holds some of it.
    let old: Vec<usize> = plan.new.iter().filter_map(|n| n.folder).chain(plan.sends.iter().map(|s| s.from)).filter_map(|p| if let Place::Old(i) = p { Some(root(i)) } else { None }).collect();
    let first = (0..tracks.len()).find(|&i| moved(i));
    let roots: Vec<usize> = (0..tracks.len()).filter(|&i| tracks[i].folder.is_none()).collect();
    // The place among the roots before which the new ones go.
    let at = match (old.iter().max(), first) {
        (Some(&i), _) => roots.iter().position(|&r| r == i).map_or(0, |p| p + 1),
        (None, Some(i)) => roots.iter().position(|&r| r == i).unwrap_or(0),
        (None, None) => roots.len(),
    };

    fn put(p: Place, depth: usize, tracks: &[Track], plan: &Plan, moved: &dyn Fn(usize) -> bool, out: &mut Vec<(Place, usize)>) {
        out.push((p, depth));
        let mut inside: Vec<Place> = Vec::new();
        if let Place::Old(i) = p {
            inside.extend((0..tracks.len()).filter(|&k| tracks[k].folder == Some(i) && !moved(k)).map(Place::Old));
        }
        inside.extend((0..plan.new.len()).filter(|&k| plan.new[k].folder == Some(p)).map(Place::New));
        if let Place::New(i) = p {
            inside.extend(plan.new[i].holds.iter().map(|&k| Place::Old(k)));
        }
        for p in inside {
            put(p, depth + 1, tracks, plan, moved, out);
        }
    }

    let mut order: Vec<Place> = roots.iter().take(at).filter(|&&i| !moved(i)).map(|&i| Place::Old(i)).collect();
    order.extend((0..plan.new.len()).filter(|&k| plan.new[k].folder.is_none()).map(Place::New));
    order.extend(roots.iter().skip(at).filter(|&&i| !moved(i)).map(|&i| Place::Old(i)));
    let mut out = Vec::new();
    for p in order {
        put(p, 0, tracks, plan, &moved, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recognise;

    fn session(names: &[(&str, Option<usize>)]) -> Vec<Track> {
        names
            .iter()
            .enumerate()
            .map(|(i, (name, folder))| Track { name: (*name).to_owned(), folder: *folder, is_folder: names.iter().any(|n| n.1 == Some(i)), is_return: name.starts_with('>'), is: recognise(name, &folder.map(|f| names[f].0).into_iter().collect::<Vec<_>>()), has_kit: false, effects: Vec::new() })
            .collect()
    }

    fn named(p: &Plan, name: &str) -> NewTrack {
        p.new.iter().find(|t| t.name == name).unwrap_or_else(|| panic!("no {name}")).clone()
    }

    #[test]
    fn a_bare_kit_gets_its_buses_and_sends() {
        let s = session(&[("Kick In", None), ("OH L", None), ("SN Top", None), ("Kick Sub", None), ("SN Bot", None), ("Tom 1", None), ("Floor Tom", None), ("OH R", None), ("HH", None), ("Talkback", None), ("Audio 7", None)]);
        let p = plan(&s);
        assert_eq!(p.new.iter().map(|t| t.name).collect::<Vec<_>>(), ["DRUMS", "KICK", "SNARE", "TOMS", "OH", "DRUM FAT", "DRUM SHORT", "DRUM LONG"]);
        assert_eq!((named(&p, "KICK").holds, named(&p, "SNARE").holds, named(&p, "TOMS").holds), (vec![0, 3], vec![2, 4], vec![5, 6]));
        assert_eq!((named(&p, "KICK").folder, named(&p, "OH").folder), (Some(Place::New(0)), None), "the cymbals stay out of what is crushed");
        assert_eq!(named(&p, "DRUMS").holds, [8]);
        assert_eq!((p.sends.len(), p.sends.iter().filter(|s| s.db == CLOSED).count()), (10, 2), "the overheads' wait silent");
        assert_eq!(p.kit, [0, 1, 2, 3, 4, 5, 6, 7], "every mic but the hat");
        assert!(p.new.iter().all(|t| !t.holds.contains(&9) && !t.holds.contains(&10)), "what is no drum stays where it is");
    }

    #[test]
    fn what_is_there_already_is_kept() {
        let s = session(&[("DRUMS", None), ("KICK", Some(0)), ("Kick In", Some(1)), ("SNARE", Some(0)), ("SN Top", Some(3)), ("> DRUM FAT", None), ("> DRUM ROOM", None), ("> DRUM LONG", None)]);
        assert_eq!(plan(&s), Plan::default());
    }

    #[test]
    fn half_a_session_gets_the_other_half() {
        let s = session(&[("DRUMS", None), ("KICK", Some(0)), ("Kick In", Some(1)), ("SN Top", None), ("> DRUM FAT", None)]);
        let p = plan(&s);
        assert_eq!(p.new.iter().map(|t| t.name).collect::<Vec<_>>(), ["SNARE", "DRUM SHORT", "DRUM LONG"]);
        assert_eq!(p.new[0].folder, Some(Place::Old(0)));
        assert_eq!(p.sends, [Send { from: Place::Old(1), to: Place::New(1), db: -5 }, Send { from: Place::New(0), to: Place::New(1), db: -2 }, Send { from: Place::New(0), to: Place::New(2), db: -2 }]);
    }

    #[test]
    fn no_drums_no_plan() {
        assert_eq!(plan(&session(&[("Click", None), ("Audio 7", None)])), Plan::default());
    }

    #[test]
    fn every_instrument_gets_its_bus_and_what_goes_beside_it() {
        let s = session(&[("Bass DI", None), ("Bass Amp", None), ("GTR L", None), ("GTR R", None), ("Lead Gtr", None), ("Hammond", None), ("Lead Vox", None), ("BGV 1", None)]);
        let p = plan(&s);
        assert_eq!(p.new.iter().map(|t| t.name).collect::<Vec<_>>(), ["BASS", "BASS FAT", "GTR", "LEAD GTR", "GTR VERB", "GTR DELAY", "KEYS", "KEYS VERB", "VOX", "BV", "VOX FAT", "VOX DOUBLE", "VOX VERB", "VOX DELAY"]);
        assert_eq!((named(&p, "BASS").holds, named(&p, "GTR").holds, named(&p, "LEAD GTR").holds), (vec![0, 1], vec![2, 3], vec![4]));
        assert!(p.kit.is_empty() && p.new.iter().all(|t| t.folder.is_none()));
        for s in &p.sends {
            let (Place::New(a), Place::New(b)) = (s.from, s.to) else { panic!("old") };
            assert_eq!(p.new[a].family(), p.new[b].family());
        }
        assert_eq!(p.sends.len(), 1 + 4 + 1 + 8);
        // What a bus is called is what it is taken for the next time.
        for (part, name, _) in BAND {
            assert_eq!(recognise(name, &[]).map(|g| g.part), Some(part), "{name}");
        }
    }

    #[test]
    fn an_instrument_mixed_by_hand_is_left_alone() {
        let s = session(&[("GITARE", None), ("Mark ritam", Some(0)), ("VOKALI", None), ("Mark", Some(2)), ("> G VERB LONG", None), ("Solo Gtr", None)]);
        let p = plan(&s);
        assert_eq!(p.new.iter().map(|t| t.name).collect::<Vec<_>>(), ["LEAD GTR", "GTR DELAY"], "the lead is new, the reverb there is used");
        assert_eq!(p.sends, [Send { from: Place::New(0), to: Place::Old(4), db: -6 }, Send { from: Place::New(0), to: Place::New(1), db: -10 }]);
    }

    /// Bass and voices come later, when they are recorded: the drums stay as they are.
    #[test]
    fn a_built_band_is_known_again() {
        let mut s = session(&[("BASS", None), ("Bass DI", Some(0)), ("VOX", None), ("Lead Vox", Some(2)), (">BASS FAT", None), (">VOX VERB", None)]);
        let on = |s: &mut Vec<Track>, i: usize, c: Chain| s[i].effects = c.effects().iter().map(|e| format!("VST3: {e} (MiteFX)")).collect();
        (s[4].name, s[5].name) = ("BASS FAT".into(), "VOX VERB".into());
        for (i, c) in [(0, Chain::Band), (2, Chain::Voice), (4, Chain::BassFat), (5, Chain::VoxVerb)] {
            on(&mut s, i, c);
        }
        let (p, at) = built(&s).expect("built");
        assert_eq!((at, p.new[0].holds.clone(), p.sends.len()), (vec![0, 4], vec![1], 1), "voices without a VOX FAT are somebody else's");
        s[0].is_folder = false;
        assert_eq!(built(&s).expect("built").1, [4]);
    }

    fn drawn(s: &[Track], p: &Plan) -> Vec<String> {
        let all = arrange(s, p);
        assert_eq!(all.len(), s.len() + p.new.len(), "every track once");
        all.iter().map(|(t, d)| format!("{}{}", "  ".repeat(*d), match t { Place::Old(i) => s[*i].name.as_str(), Place::New(i) => p.new[*i].name })).collect()
    }

    #[test]
    fn the_drums_come_together_where_the_first_of_them_was() {
        let s = session(&[("Click", None), ("Kick In", None), ("OH L", None), ("SN Top", None), ("Bass", None), ("HH", None)]);
        assert_eq!(drawn(&s, &plan(&s)), ["Click", "DRUMS", "  KICK", "    Kick In", "  SNARE", "    SN Top", "  HH", "OH", "  OH L", "DRUM FAT", "DRUM SHORT", "DRUM LONG", "BASS", "  Bass", "BASS FAT"]);
    }

    #[test]
    fn new_ones_join_the_drums_that_are_there() {
        let s = session(&[("Click", None), ("DRUMS", None), ("KICK", Some(1)), ("Kick In", Some(2)), ("Talk", None), ("SN Top", None)]);
        assert_eq!(drawn(&s, &plan(&s)), ["Click", "DRUMS", "  KICK", "    Kick In", "  SNARE", "    SN Top", "DRUM FAT", "DRUM SHORT", "DRUM LONG", "Talk"]);
    }

    #[test]
    fn nothing_to_do_moves_nothing() {
        let s = session(&[("A", None), ("B", Some(0)), ("C", Some(1)), ("D", None)]);
        assert_eq!(arrange(&s, &Plan::default()), [(Place::Old(0), 0), (Place::Old(1), 1), (Place::Old(2), 2), (Place::Old(3), 0)]);
    }

    #[test]
    fn what_was_built_is_known_again() {
        let mut s = session(&[("DRUMS", None), ("KICK", Some(0)), ("Kick In", Some(1)), ("SNARE", Some(0)), ("SN Top", Some(3)), ("SN Bot", Some(3)), ("HH", Some(0)), ("OH", None), ("OH L", Some(7)), (">DRUM FAT", None), (">DRUM LONG", None)]);
        let on = |s: &mut Vec<Track>, i: usize, e: &[&str]| s[i].effects = e.iter().map(|e| format!("VST3: {e} (MiteFX)")).collect();
        for i in [1, 3] {
            on(&mut s, i, &["Mite Shape", "Mite Comp", "Mite Sat"]);
        }
        on(&mut s, 0, &["Mite Comp", "Mite EQ", "Mite Sat"]);
        on(&mut s, 7, &["Mite Comp", "Mite EQ"]);
        assert_eq!(built(&s), None, "no parallel track: somebody else's");
        (s[9].name, s[10].name) = ("DRUM FAT".into(), "DRUM LONG".into());
        on(&mut s, 9, &["Mite EQ", "Mite Comp"]);
        on(&mut s, 10, &["Mite Verb"]);
        let (p, at) = built(&s).expect("built");
        assert_eq!(at, [0, 1, 3, 7, 9, 10]);
        assert_eq!((&p.new[2].holds[..], p.new[2].folder, &p.new[0].holds[..]), (&[4, 5][..], Some(Place::New(0)), &[6][..]));
        assert_eq!(p.sends.len(), 4, "three to FAT, the snare to LONG: {:?}", p.sends);
        // A bus with other effects on it is not one of them.
        on(&mut s, 3, &["Pro-Q 4"]);
        assert_eq!(built(&s).expect("built").1, [0, 1, 7, 9, 10]);
    }
}
