//! A project that is not one: REAPER's part, as far as Mite Mix sees it.

#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use mite_mix::desk::{Desk, Project};
use mite_plugin::session::{Change, Open, SessionTrack};

pub const BARE: [&str; 16] = ["Click", "Kick In", "Kick Sub", "SN Top", "SN Bot", "Rack", "Floor", "HH", "OH L", "OH R", "Bass DI", "GTR L", "GTR R", "Mark", "Lead Vox", "BGV 1"];

#[derive(Default)]
pub struct Fake(pub Mutex<(i32, Vec<SessionTrack>)>, pub Mutex<Vec<Change>>, pub std::sync::atomic::AtomicU32);

impl Project for Fake {
    fn edits(&self) -> Option<i32> {
        Some(self.0.lock().unwrap().0)
    }
    fn tracks(&self) -> Option<Vec<SessionTrack>> {
        Some(self.0.lock().unwrap().1.clone())
    }
    fn change(&self, c: &Change) -> Result<Open, &'static str> {
        let mut project = self.0.lock().unwrap();
        if project.1 != c.seen {
            return Err("The project has changed since");
        }
        let mut all = c.seen.clone();
        all.extend(c.add.iter().enumerate().map(|(i, a)| SessionTrack { id: format!("new {i}"), name: a.name.clone(), ..SessionTrack::default() }));
        for (_, to, _) in &c.sends {
            all[*to].receives += 1;
        }
        let (mut out, mut around): (Vec<SessionTrack>, Vec<usize>) = (Vec::new(), Vec::new());
        for (k, (i, depth)) in c.order.iter().enumerate() {
            around.truncate(*depth);
            let is_folder = c.order.get(k + 1).is_some_and(|n| n.1 > *depth);
            out.push(SessionTrack { folder: around.last().copied(), is_folder, ..all[*i].clone() });
            around.push(k);
        }
        *project = (project.0 + 1, out);
        self.1.lock().unwrap().push(c.clone());
        Ok(Open::default())
    }
    fn arrived(&self, _: &Open) -> bool {
        false
    }
    fn close(&self) {
        self.2.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }
}

/// A desk over recorded tracks of these names.
pub fn desk(names: &[&str]) -> (Arc<Desk>, Arc<Fake>) {
    let tracks = names.iter().enumerate().map(|(i, n)| SessionTrack { id: format!("{i}"), name: (*n).to_owned(), items: 1, ..SessionTrack::default() }).collect();
    let fake = Arc::new(Fake(Mutex::new((1, tracks)), Mutex::default(), 0.into()));
    let desk = Arc::new(Desk::default());
    desk.set_host(Some((fake.clone(), Arc::new(|job| job()))));
    desk.look();
    (desk, fake)
}
