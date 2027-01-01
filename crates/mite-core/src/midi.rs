//! MIDI learn: which controller moves which parameter. One map an instance, shared by the audio
//! thread (a controller moved), the editor (pick a control, then move a knob) and the saved state.
//!
//! Parameters are known by their place in the plugin's list here; the state keeps their IDs.

use std::sync::atomic::{AtomicU32, Ordering};

/// 120 and up are not controllers but messages to the instrument ("all notes off"), which hosts
/// send by themselves when the transport stops.
pub const CONTROLLERS: usize = 120;

/// No parameter. (Places are kept plus one.)
const NONE: u32 = 0;

#[derive(Debug)]
pub struct MidiMap {
    links: [AtomicU32; CONTROLLERS],
    /// The parameter the next controller to move will be linked to.
    armed: AtomicU32,
    /// Counts every change, for whoever draws it.
    changes: AtomicU32,
}

impl Default for MidiMap {
    fn default() -> Self {
        Self { links: [const { AtomicU32::new(NONE) }; CONTROLLERS], armed: AtomicU32::new(NONE), changes: AtomicU32::new(0) }
    }
}

impl MidiMap {
    /// A controller moved: the parameter it moves, if any. An armed parameter is linked to it
    /// first. Audio thread: lock- and allocation-free.
    pub fn moved(&self, cc: u8) -> Option<usize> {
        let link = self.links.get(usize::from(cc))?;
        let armed = self.armed.swap(NONE, Ordering::AcqRel);
        if armed != NONE {
            self.link(armed as usize - 1, cc);
        }
        (link.load(Ordering::Acquire) as usize).checked_sub(1)
    }

    /// Links `param` to `cc`, and to nothing else; whatever `cc` moved before, it no longer does.
    pub fn link(&self, param: usize, cc: u8) {
        self.unlink(param);
        if let Some(link) = self.links.get(usize::from(cc)) {
            link.store(param as u32 + 1, Ordering::Release);
        }
        self.changes.fetch_add(1, Ordering::AcqRel);
    }

    pub fn unlink(&self, param: usize) {
        for link in &self.links {
            let _ = link.compare_exchange(param as u32 + 1, NONE, Ordering::AcqRel, Ordering::Acquire);
        }
        self.changes.fetch_add(1, Ordering::AcqRel);
    }

    pub fn clear(&self) {
        for link in &self.links {
            link.store(NONE, Ordering::Release);
        }
        self.changes.fetch_add(1, Ordering::AcqRel);
    }

    /// The controller that moves `param`.
    pub fn controller(&self, param: usize) -> Option<u8> {
        self.links.iter().position(|l| l.load(Ordering::Acquire) == param as u32 + 1).map(|cc| cc as u8)
    }

    /// Every link, as controller and parameter.
    pub fn links(&self) -> impl Iterator<Item = (u8, usize)> + '_ {
        self.links.iter().enumerate().filter_map(|(cc, l)| Some((cc as u8, (l.load(Ordering::Acquire) as usize).checked_sub(1)?)))
    }

    /// Waits for a controller to link to `param` (`None`: for nothing any more).
    pub fn arm(&self, param: Option<usize>) {
        self.armed.store(param.map_or(NONE, |p| p as u32 + 1), Ordering::Release);
        self.changes.fetch_add(1, Ordering::AcqRel);
    }

    pub fn armed(&self) -> Option<usize> {
        (self.armed.load(Ordering::Acquire) as usize).checked_sub(1)
    }

    pub fn changes(&self) -> u32 {
        self.changes.load(Ordering::Acquire)
    }

    /// The links as the state keeps them: "74=freq;1=gain". Empty without any.
    pub fn save<'a>(&self, id: impl Fn(usize) -> Option<&'a str>) -> String {
        let links: Vec<String> = self.links().filter_map(|(cc, p)| Some(format!("{cc}={}", id(p)?))).collect();
        links.join(";")
    }

    /// Takes the links of a saved state in place of its own. What it cannot read, or a parameter
    /// there is none of, is left out.
    pub fn load(&self, saved: &str, place: impl Fn(&str) -> Option<usize>) {
        self.arm(None);
        self.clear();
        for (cc, id) in saved.split(';').filter_map(|l| l.split_once('=')) {
            if let (Ok(cc @ 0..=119), Some(p)) = (cc.parse::<u8>(), place(id)) {
                self.link(p, cc);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDS: [&str; 3] = ["freq", "gain", "q"];

    fn saved(m: &MidiMap) -> String {
        m.save(|p| IDS.get(p).copied())
    }

    fn load(m: &MidiMap, s: &str) {
        m.load(s, |id| IDS.iter().position(|i| *i == id));
    }

    #[test]
    fn the_first_controller_after_arming_is_linked_and_moves_it_at_once() {
        let m = MidiMap::default();
        assert_eq!(m.moved(74), None);
        m.arm(Some(1));
        assert_eq!((m.moved(74), m.armed()), (Some(1), None));
        assert_eq!((m.moved(75), m.moved(74)), (None, Some(1)), "only that one");
    }

    #[test]
    fn what_a_host_sends_on_stop_is_no_controller() {
        let m = MidiMap::default();
        m.arm(Some(1));
        assert_eq!((m.moved(123), m.moved(255), m.armed()), (None, None, Some(1)));
    }

    #[test]
    fn a_link_is_one_to_one() {
        let m = MidiMap::default();
        m.link(0, 10);
        m.link(0, 11);
        assert_eq!((m.moved(10), m.controller(0)), (None, Some(11)), "learned again: the old knob lets go");
        m.link(2, 11);
        assert_eq!((m.controller(0), m.moved(11)), (None, Some(2)));
        m.unlink(2);
        assert_eq!(m.links().count(), 0);
    }

    #[test]
    fn links_survive_saving_and_a_state_replaces_them() {
        let m = MidiMap::default();
        m.link(0, 0);
        m.link(2, 119);
        assert_eq!(saved(&m), "0=freq;119=q");
        let n = MidiMap::default();
        n.link(1, 5);
        n.arm(Some(1));
        load(&n, &saved(&m));
        assert_eq!((saved(&n), n.armed()), (saved(&m), None));
        load(&n, "");
        assert_eq!(saved(&n), "", "a state without links has none");
        load(&n, "120=freq;128=freq;x=gain;7=gone;;9=gain");
        assert_eq!(saved(&n), "9=gain");
    }
}
