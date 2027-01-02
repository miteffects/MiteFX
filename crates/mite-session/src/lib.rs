//! MiteMix without a host (docs/design/mix-brief.md): [`recognise`] says what each track is from
//! its name and the folder it is in, [`plan`] what a session of such tracks still needs. Nothing
//! here touches a project: a plan is shown, confirmed, and only then carried out elsewhere.

mod names;
mod plan;

pub use names::{recognise, Guess, Mic, Part};
pub use plan::{BAND, CLOSED, beside, built, arrange, plan, Chain, Family, NewTrack, Plan, Place, Send, Track};
