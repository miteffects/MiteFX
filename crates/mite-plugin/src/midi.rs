//! MIDI learn for every plugin (`mite_core::midi`): `Plugin::params` hands out [`params`], which
//! saves the links with the state, and `Plugin::midi_controllers` hands out [`controllers`]. The
//! wrapper (our nih-plug fork) moves the parameter at the controller's own sample, window open or
//! not, and tells the host. The process loops know nothing of it.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, Weak};

use mite_core::MidiMap;
use nih_plug::prelude::{MidiControllers, ParamPtr, Params};

/// The links' field in the state (frozen). Written only when there are any.
pub const MIDI_KEY: &str = "mitefx_midi";

/// An instance's links, with what its parameters are called.
pub struct Learn {
    /// Keeps the pointers below alive.
    params: Arc<dyn Params>,
    list: Vec<(String, ParamPtr)>,
    pub map: MidiMap,
}

// SAFETY: the pointers go into `params`, which is kept alive here; nih-plug reads and writes
// parameters atomically.
unsafe impl Send for Learn {}
unsafe impl Sync for Learn {}

/// Every instance, by the address of its parameters (see `rest::windows`).
static INSTANCES: Mutex<Vec<(usize, Weak<Learn>)>> = Mutex::new(Vec::new());

/// The links of the instance with these parameters. Main thread.
pub(crate) fn learn(params: &Arc<dyn Params>) -> Arc<Learn> {
    let at = Arc::as_ptr(params).cast::<()>() as usize;
    let mut all = INSTANCES.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|(_, l)| l.strong_count() > 0);
    if let Some(l) = all.iter().find(|(a, _)| *a == at).and_then(|(_, l)| l.upgrade()) {
        return l;
    }
    let list = params.param_map().into_iter().map(|(id, ptr, _)| (id, ptr)).collect();
    let l = Arc::new(Learn { params: params.clone(), list, map: MidiMap::default() });
    all.push((at, Arc::downgrade(&l)));
    l
}

/// For `Plugin::params`: the plugin's parameters, whose state also holds the links.
pub fn params(params: Arc<dyn Params>) -> Arc<dyn Params> {
    learn(&params)
}

/// For `Plugin::midi_controllers`.
pub fn controllers(params: Arc<dyn Params>) -> Option<Arc<dyn MidiControllers>> {
    Some(learn(&params))
}

impl Learn {
    pub fn place(&self, id: &str) -> Option<usize> {
        self.list.iter().position(|(i, _)| i == id)
    }

    pub fn id(&self, place: usize) -> Option<&str> {
        self.list.get(place).map(|(id, _)| id.as_str())
    }
}

/// What the editor's window shows and changes.
impl mite_ui::MidiLinks for Learn {
    fn links(&self) -> Vec<(u8, String)> {
        self.map.links().filter_map(|(cc, p)| Some((cc, self.id(p)?.to_owned()))).collect()
    }

    fn name(&self, id: &str) -> String {
        // SAFETY: see above.
        self.list.iter().find(|(i, _)| i == id).map_or_else(String::new, |(_, p)| unsafe { p.name() }.to_owned())
    }

    fn armed(&self) -> Option<String> {
        self.map.armed().and_then(|p| self.id(p)).map(str::to_owned)
    }

    fn arm(&self, id: Option<&str>) {
        self.map.arm(id.and_then(|i| self.place(i)));
    }

    fn unlink(&self, id: &str) {
        if let Some(p) = self.place(id) {
            self.map.unlink(p);
        }
    }

    fn changes(&self) -> u32 {
        self.map.changes()
    }
}

impl MidiControllers for Learn {
    fn moved(&self, _channel: u8, cc: u8, value: f32) -> Option<(ParamPtr, f32)> {
        let (_, param) = self.list.get(self.map.moved(cc)?)?;
        Some((*param, value))
    }
}

// SAFETY: the pointers come from `params`, which lives as long as this does.
unsafe impl Params for Learn {
    fn param_map(&self) -> Vec<(String, ParamPtr, String)> {
        self.params.param_map()
    }

    fn serialize_fields(&self) -> BTreeMap<String, String> {
        let mut fields = self.params.serialize_fields();
        let links = self.map.save(|p| self.id(p));
        if !links.is_empty() {
            fields.insert(MIDI_KEY.to_owned(), links);
        }
        fields
    }

    fn deserialize_fields(&self, fields: &BTreeMap<String, String>) {
        self.map.load(fields.get(MIDI_KEY).map_or("", String::as_str), |id| self.place(id));
        self.params.deserialize_fields(fields);
    }
}
