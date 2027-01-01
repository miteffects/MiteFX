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
}

/// A track that will be there: an old one, or a new one (its place in [`Plan::new`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Old(usize),
    New(usize),
}

/// The effects on a new track, first to last. Their settings come later, from the sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chain {
    /// One drum's microphones together.
    Drum,
    /// All drums but the cymbals.
    Drums,
    Overheads,
    /// Parallel: crushed, beside the drums.
    Fat,
    /// A reverb, all wet.
    Room,
}

impl Chain {
    pub fn effects(self) -> &'static [&'static str] {
        match self {
            Chain::Drum => &["Mite Shape", "Mite Comp", "Mite Sat", "Mite Limit"],
            Chain::Drums => &["Mite Comp", "Mite EQ", "Mite Sat"],
            Chain::Overheads => &["Mite Comp", "Mite EQ"],
            Chain::Fat => &["Mite EQ", "Mite Comp"],
            Chain::Room => &["Mite Verb"],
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
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub new: Vec<NewTrack>,
    pub sends: Vec<Send>,
}

impl Plan {
    fn add(&mut self, name: &'static str, chain: Chain, folder: Option<Place>, holds: Vec<usize>) -> Place {
        self.new.push(NewTrack { name, chain, folder, holds });
        Place::New(self.new.len() - 1)
    }
}

/// The drums of a session: a bus each for kick, snare and toms in one for the drums, the overheads
/// beside it (so that what crushes the drums leaves the cymbals alone), and from the three buses
/// a send to FAT and one to ROOM.
pub fn plan(tracks: &[Track]) -> Plan {
    let mut plan = Plan::default();
    let part = |t: &Track| t.is.map(|g| g.part).filter(|_| !t.is_return);
    let old_bus = |name: &dyn Fn(&Track) -> bool| tracks.iter().position(|t| t.is_folder && !t.is_return && name(t));
    // Loose sources: those in a folder are where somebody wanted them.
    let loose = |p: Part| -> Vec<usize> { (0..tracks.len()).filter(|&i| !tracks[i].is_folder && tracks[i].folder.is_none() && part(&tracks[i]) == Some(p)).collect() };
    let is_drums = |t: &Track| t.name.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|w| ["drums", "drum", "bubnjevi", "kit"].contains(&w));

    let buses = [(Part::Kick, "KICK"), (Part::Snare, "SNARE"), (Part::Tom, "TOMS")];
    let wanted: Vec<_> = buses.iter().map(|&(p, name)| (name, old_bus(&|t| part(t) == Some(p)), loose(p))).collect();
    if wanted.iter().all(|(_, old, loose)| old.is_none() && loose.is_empty()) {
        return plan;
    }
    let drums = match old_bus(&is_drums) {
        Some(i) => Place::Old(i),
        None => plan.add("DRUMS", Chain::Drums, None, Vec::new()),
    };
    let mut feed = Vec::new();
    for (name, old, loose) in wanted {
        match old {
            Some(i) => feed.push(Place::Old(i)),
            None if !loose.is_empty() => feed.push(plan.add(name, Chain::Drum, Some(drums), loose)),
            None => {}
        }
    }
    // Hats, rooms and percussion need no bus of their own.
    let others: Vec<usize> = [Part::Hat, Part::DrumRoom, Part::Percussion].into_iter().flat_map(loose).collect();
    if let Place::New(d) = drums {
        plan.new[d].holds = others;
    }
    let overheads = loose(Part::Overhead);
    if !overheads.is_empty() && old_bus(&|t| part(t) == Some(Part::Overhead)).is_none() {
        plan.add("OH", Chain::Overheads, None, overheads);
    }
    for (name, words, chain) in [("DRUM FAT", ["fat", "smash", "crush", "parallel"].as_slice(), Chain::Fat), ("DRUM ROOM", ["room", "long", "verb", "reverb"].as_slice(), Chain::Room)] {
        let there = tracks.iter().any(|t| t.is_return && is_drums(t) && words.iter().any(|w| t.name.to_lowercase().contains(w)));
        if !there {
            let to = plan.add(name, chain, None, Vec::new());
            plan.sends.extend(feed.iter().map(|&from| Send { from, to }));
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recognise;

    fn session(names: &[(&str, Option<usize>)]) -> Vec<Track> {
        names
            .iter()
            .enumerate()
            .map(|(i, (name, folder))| Track { name: (*name).to_owned(), folder: *folder, is_folder: names.iter().any(|n| n.1 == Some(i)), is_return: name.starts_with('>'), is: recognise(name, &folder.map(|f| names[f].0).into_iter().collect::<Vec<_>>()) })
            .collect()
    }

    fn named(p: &Plan, name: &str) -> NewTrack {
        p.new.iter().find(|t| t.name == name).unwrap_or_else(|| panic!("no {name}")).clone()
    }

    #[test]
    fn a_bare_kit_gets_its_buses_and_sends() {
        let s = session(&[("Kick In", None), ("OH L", None), ("SN Top", None), ("Kick Sub", None), ("SN Bot", None), ("Tom 1", None), ("Floor Tom", None), ("OH R", None), ("HH", None), ("Bass DI", None), ("Audio 7", None)]);
        let p = plan(&s);
        assert_eq!(p.new.iter().map(|t| t.name).collect::<Vec<_>>(), ["DRUMS", "KICK", "SNARE", "TOMS", "OH", "DRUM FAT", "DRUM ROOM"]);
        assert_eq!((named(&p, "KICK").holds, named(&p, "SNARE").holds, named(&p, "TOMS").holds), (vec![0, 3], vec![2, 4], vec![5, 6]));
        assert_eq!((named(&p, "KICK").folder, named(&p, "OH").folder), (Some(Place::New(0)), None), "the cymbals stay out of what is crushed");
        assert_eq!(named(&p, "DRUMS").holds, [8]);
        assert_eq!(p.sends.len(), 6);
        assert!(p.new.iter().all(|t| !t.holds.contains(&9) && !t.holds.contains(&10)), "what is no drum stays where it is");
    }

    #[test]
    fn what_is_there_already_is_kept() {
        let s = session(&[("DRUMS", None), ("KICK", Some(0)), ("Kick In", Some(1)), ("SNARE", Some(0)), ("SN Top", Some(3)), ("> DRUM FAT", None), ("> DRUM LONG", None)]);
        assert_eq!(plan(&s), Plan::default());
    }

    #[test]
    fn half_a_session_gets_the_other_half() {
        let s = session(&[("DRUMS", None), ("KICK", Some(0)), ("Kick In", Some(1)), ("SN Top", None), ("> DRUM FAT", None)]);
        let p = plan(&s);
        assert_eq!(p.new.iter().map(|t| t.name).collect::<Vec<_>>(), ["SNARE", "DRUM ROOM"]);
        assert_eq!(p.new[0].folder, Some(Place::Old(0)));
        assert_eq!(p.sends, [Send { from: Place::Old(1), to: Place::New(1) }, Send { from: Place::New(0), to: Place::New(1) }]);
    }

    #[test]
    fn no_drums_no_plan() {
        assert_eq!(plan(&session(&[("Bass", None), ("Vox", None)])), Plan::default());
    }
}
