//! What a session still needs: folders around its drums, and the sends beside them. It only adds.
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
}

impl Chain {
    pub fn effects(self) -> &'static [&'static str] {
        match self {
            Chain::Drum => &["Mite Shape", "Mite EQ", "Mite Comp", "Mite Sat"],
            Chain::Drums => &["Mite Comp", "Mite EQ", "Mite Sat"],
            Chain::Overheads => &["Mite Shape", "Mite EQ", "Mite Comp", "Mite Sat"],
            Chain::Fat => &["Mite EQ", "Mite Comp", "Mite Sat"],
            Chain::Short | Chain::Long => &["Mite Verb"],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTrack {
    pub name: &'static str,
    pub chain: Chain,
    pub folder: Option<Place>,
    /// Old tracks that move into it, in their order.
    pub holds: Vec<usize>,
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

/// The returns beside the drums: what each is called, what else it may be called, and what it is.
const BESIDE: [(&str, &[&str], Chain); 3] = [
    ("DRUM FAT", &["fat", "smash", "crush", "parallel"], Chain::Fat),
    ("DRUM SHORT", &["short", "room", "ambience"], Chain::Short),
    ("DRUM LONG", &["long", "hall", "plate", "chamber", "verb", "reverb"], Chain::Long),
];

fn is_drums(t: &Track) -> bool {
    t.name.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|w| ["drums", "drum", "bubnjevi", "kit"].contains(&w))
}

/// What goes where: a kick in a long reverb is mud, and so are cymbals.
fn goes(from: Part, to: Chain) -> bool {
    to != Chain::Long || !matches!(from, Part::Kick | Part::Overhead)
}

/// The session's return of this kind for its drums.
pub fn beside(tracks: &[Track], chain: Chain) -> Option<usize> {
    let words = BESIDE.iter().find(|b| b.2 == chain)?.1;
    tracks.iter().position(|t| t.is_return && is_drums(t) && words.iter().any(|w| t.name.to_lowercase().contains(w)))
}

/// A send that is there to be turned up, and silent until then, dB.
pub const CLOSED: i32 = -150;

/// As the user had them on a real kit (2027-01-02), the toms as far under the snare as before.
fn send_db(from: Part, to: Chain) -> i32 {
    match (from, to) {
        (Part::Overhead, _) => CLOSED,
        (Part::Kick | Part::Snare, Chain::Fat) => 1,
        (Part::Kick, _) => -5,
        _ => -2,
    }
}

/// What an earlier build made, as the plan it would be now, and the track each of its new ones is.
/// A track counts by its name and by having the effects of its chain that were always there, and
/// only beside a DRUM FAT: a bus somebody made by hand is theirs.
pub fn built(tracks: &[Track]) -> Option<(Plan, Vec<usize>)> {
    let chains = [("DRUMS", Chain::Drums), ("KICK", Chain::Drum), ("SNARE", Chain::Drum), ("TOMS", Chain::Drum), ("OH", Chain::Overheads), ("DRUM FAT", Chain::Fat), ("DRUM SHORT", Chain::Short), ("DRUM ROOM", Chain::Short), ("DRUM LONG", Chain::Long)];
    let mut ours: Vec<(usize, &'static str, Chain)> = Vec::new();
    for (name, chain) in chains {
        // (The EQ of the single drums came later, and so did what saturates FAT, and what shapes and
        // saturates the overheads.)
        let has = |t: &Track| chain.effects().iter().filter(|e| !matches!((chain, **e), (Chain::Drum, "Mite EQ") | (Chain::Fat | Chain::Overheads, "Mite Sat") | (Chain::Overheads, "Mite Shape"))).all(|e| t.effects.iter().any(|h| h.contains(e)));
        if let Some(i) = tracks.iter().position(|t| t.name == name && has(t)).filter(|_| ours.iter().all(|o| o.2 == Chain::Drum || o.2 != chain)) {
            ours.push((i, name, chain));
        }
    }
    if ours.iter().all(|o| o.2 != Chain::Fat) {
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
    for (k, o) in ours.iter().enumerate().filter(|o| BESIDE.iter().any(|b| b.2 == o.1 .2)) {
        for (j, b) in ours.iter().enumerate().filter(|b| matches!(b.1 .2, Chain::Drum | Chain::Overheads)) {
            let part = match b.1 { "KICK" => Part::Kick, "SNARE" => Part::Snare, "OH" => Part::Overhead, _ => Part::Tom };
            if goes(part, o.2) {
                plan.sends.push(Send { from: Place::New(j), to: Place::New(k), db: send_db(part, o.2) });
            }
        }
    }
    Some((plan, ours.iter().map(|o| o.0).collect()))
}

/// The drums of a session: a bus each for kick, snare and toms in one for the drums, the overheads
/// beside it (so that what crushes the drums leaves the cymbals alone), and from the three buses
/// a send to FAT and to the short and the long reverb.
pub fn plan(tracks: &[Track]) -> Plan {
    let mut plan = Plan::default();
    let part = |t: &Track| t.is.map(|g| g.part).filter(|_| !t.is_return);
    let old_bus = |name: &dyn Fn(&Track) -> bool| tracks.iter().position(|t| t.is_folder && !t.is_return && name(t));
    // Loose sources: those in a folder are where somebody wanted them.
    let loose = |p: Part| -> Vec<usize> { (0..tracks.len()).filter(|&i| !tracks[i].is_folder && tracks[i].folder.is_none() && part(&tracks[i]) == Some(p)).collect() };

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
    for (name, _, chain) in BESIDE {
        let feed: Vec<_> = feed.iter().filter(|f| goes(f.0, chain)).collect();
        if feed.iter().all(|f| f.0 == Part::Overhead) {
            continue;
        }
        if beside(tracks, chain).is_none() {
            let to = plan.add(name, chain, None, Vec::new());
            plan.sends.extend(feed.iter().map(|&&(p, from)| Send { from, to, db: send_db(p, chain) }));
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
        let s = session(&[("Kick In", None), ("OH L", None), ("SN Top", None), ("Kick Sub", None), ("SN Bot", None), ("Tom 1", None), ("Floor Tom", None), ("OH R", None), ("HH", None), ("Bass DI", None), ("Audio 7", None)]);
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
        assert_eq!(plan(&session(&[("Bass", None), ("Vox", None)])), Plan::default());
    }

    fn drawn(s: &[Track], p: &Plan) -> Vec<String> {
        let all = arrange(s, p);
        assert_eq!(all.len(), s.len() + p.new.len(), "every track once");
        all.iter().map(|(t, d)| format!("{}{}", "  ".repeat(*d), match t { Place::Old(i) => s[*i].name.as_str(), Place::New(i) => p.new[*i].name })).collect()
    }

    #[test]
    fn the_drums_come_together_where_the_first_of_them_was() {
        let s = session(&[("Click", None), ("Kick In", None), ("OH L", None), ("SN Top", None), ("Bass", None), ("HH", None)]);
        assert_eq!(drawn(&s, &plan(&s)), ["Click", "DRUMS", "  KICK", "    Kick In", "  SNARE", "    SN Top", "  HH", "OH", "  OH L", "DRUM FAT", "DRUM SHORT", "DRUM LONG", "Bass"]);
    }

    #[test]
    fn new_ones_join_the_drums_that_are_there() {
        let s = session(&[("Bass", None), ("DRUMS", None), ("KICK", Some(1)), ("Kick In", Some(2)), ("Vox", None), ("SN Top", None)]);
        assert_eq!(drawn(&s, &plan(&s)), ["Bass", "DRUMS", "  KICK", "    Kick In", "  SNARE", "    SN Top", "DRUM FAT", "DRUM SHORT", "DRUM LONG", "Vox"]);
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
