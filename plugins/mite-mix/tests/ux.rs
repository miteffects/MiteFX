//! The shared editor gates (`mite_ui::testing`), and the whole way from a list to a built session.

mod common;

use common::{desk, BARE};
use mite_mix::desk::Project;
use mite_mix::editor::{MixView, ACCENT};
use mite_session::Part;
use mite_ui::kurbo::Point;
use mite_ui::{MemoryParamHost, Modifiers, MouseButton, UiEvent, View};

fn make() -> (MixView, MemoryParamHost) {
    (MixView::new(desk(&BARE).0), MemoryParamHost::new())
}

mite_ui::ux_tests!(ACCENT, make);

fn click(v: &mut MixView, pos: Point) {
    let (host, mods) = (MemoryParamHost::new(), Modifiers::default());
    v.event(&UiEvent::PointerDown { pos, button: MouseButton::Left, mods }, &host);
    v.event(&UiEvent::PointerUp { pos, button: MouseButton::Left, mods }, &host);
    v.tick(&host);
}

/// Until the build that runs is through.
fn built(desk: &mite_mix::desk::Desk) {
    let start = std::time::Instant::now();
    while desk.listening().is_some() {
        assert!(start.elapsed().as_secs() < 60, "it listens for ever");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn a_build_that_is_stopped_changes_nothing() {
    let (desk, project) = common::playing(&BARE, vec![vec![0.1; 48_000 * 20]; BARE.len()]);
    desk.build(desk.picture());
    desk.stop();
    built(&desk);
    assert!(project.1.lock().unwrap().is_empty());
    assert!(!desk.picture().plan.new.is_empty());
}

#[test]
fn build_makes_what_was_shown_and_then_has_nothing_left_to_do() {
    let (desk, project) = desk(&BARE);
    let mut v = MixView::new(desk.clone());
    assert_eq!(desk.picture().plan.new.len(), 8);
    click(&mut v, MixView::build_point());
    built(&desk);
    v.tick(&MemoryParamHost::new());
    let names = |p: &common::Fake| p.0.lock().unwrap().1.iter().map(|t| t.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&project), ["Click", "DRUMS", "KICK", "Kick In", "Kick Sub", "SNARE", "SN Top", "SN Bot", "TOMS", "Rack", "Floor", "HH", "OH", "OH L", "OH R", "DRUM FAT", "DRUM SHORT", "DRUM LONG", "Talk 1", "Ref L", "Ref R", "Mark", "Talk 2", "Talk 3"]);
    assert!(desk.note().starts_with("8 tracks added"), "{}", desk.note());
    assert!(desk.picture().plan.new.is_empty(), "built once, nothing is missing: {:?}", desk.picture().plan);
    click(&mut v, MixView::build_point());
    built(&desk);
    assert_eq!(project.1.lock().unwrap().len(), 1, "a second press does nothing");
}

#[test]
fn a_project_changed_since_is_left_alone() {
    let (desk, project) = desk(&BARE);
    let shown = desk.picture();
    project.0.lock().unwrap().1[3].name = "Something".into();
    desk.build(shown);
    built(&desk);
    assert!(project.1.lock().unwrap().is_empty());
    assert_eq!(desk.note(), "The project has changed since");
}

/// What was built stays said when REAPER counts the edit, which is after the undo step closed.
#[test]
fn what_was_built_stays_said() {
    let (desk, project) = desk(&BARE);
    desk.build(desk.picture());
    built(&desk);
    project.close("");
    desk.look();
    assert!(desk.note().contains("tracks added"), "{:?}", desk.note());
}

/// Faders move while it listens, and after: neither stops the build nor takes back what it said.
#[test]
fn a_moved_fader_is_no_other_project() {
    let (desk, project) = desk(&BARE);
    let shown = desk.picture();
    let fader = |v: f64| {
        let mut p = project.0.lock().unwrap();
        p.0 += 1;
        p.1[3].gain = (v, v);
        p.1[3].changed = !p.1[3].changed;
    };
    fader(0.5);
    desk.build(shown);
    built(&desk);
    assert_eq!(project.1.lock().unwrap().len(), 1, "{}", desk.note());
    fader(0.7);
    desk.look();
    assert!(desk.note().contains("tracks added"), "{}", desk.note());
    assert_eq!(desk.picture().seen[3].gain, (0.7, 0.7), "the next build hears it as it is now");
}

/// However it goes on: an undo step left open would swallow all that the user does after it.
#[test]
fn the_undo_step_is_always_closed_once() {
    let closed = |p: &common::Fake| p.2.load(std::sync::atomic::Ordering::Acquire);
    let (gone, project) = desk(&BARE);
    gone.build(gone.picture());
    built(&gone);
    assert_eq!(closed(&project), 0);
    gone.set_host(None);
    assert_eq!(closed(&project), 1, "the plugin was removed");
    let (_stays, late) = {
        let (d, p) = desk(&BARE);
        d.build(d.picture());
        (d, p)
    };
    let start = std::time::Instant::now();
    while closed(&late) == 0 && start.elapsed().as_secs() < 20 {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert_eq!((closed(&late), closed(&project)), (1, 1), "the settings never came");
}

/// REAPER answers when it likes, also between a view's tick and its drawing: the window once took
/// the list for drawn and stayed empty.
#[test]
fn an_answer_just_before_the_drawing_is_drawn_next() {
    let desk = desk(&BARE).0;
    let (mut v, host) = (MixView::new(desk.clone()), MemoryParamHost::new());
    let theme = mite_ui::Theme::load(mite_ui::ThemeKind::Dark, ACCENT);
    let (mut text, size) = (mite_ui::Typesetter::new(), v.logical_size());
    let mut draw = |v: &mut MixView| v.draw(&mut mite_ui::DrawCx { scene: &mut Default::default(), theme: &theme, text: &mut text, host: &host, size, fx: &mut Default::default() });
    assert!(v.tick(&host));
    desk.say(5, None);
    draw(&mut v);
    assert!(v.tick(&host), "the new list waits to be drawn");
    draw(&mut v);
    assert!(!v.tick(&host), "nothing new, nothing to draw");
}

#[test]
fn what_the_user_says_counts_and_is_kept() {
    let (desk, _) = desk(&BARE);
    desk.say(13, Some(Part::Snare));
    assert!(desk.picture().plan.new.iter().any(|n| n.name == "SNARE" && n.holds == [3, 4, 13]));
    desk.say(5, None);
    desk.say(6, None);
    assert!(desk.picture().plan.new.iter().all(|n| n.name != "TOMS"), "left alone");
    let again = common::desk(&BARE).0;
    again.set_said(desk.said());
    assert_eq!(again.picture(), desk.picture());
}

#[test]
fn a_track_without_a_host_is_no_trouble() {
    let desk = std::sync::Arc::new(mite_mix::desk::Desk::default());
    let mut v = MixView::new(desk.clone());
    click(&mut v, MixView::build_point());
    assert!(!desk.has_host());
}

/// Their places among the drums with macros.
const KICK: usize = 0;
const SNARE: usize = 1;

/// A built session with the undo step closed, and its window at the snare.
fn mixed() -> (MixView, std::sync::Arc<mite_mix::desk::Desk>, std::sync::Arc<common::Fake>) {
    let (desk, project) = common::playing(&BARE, common::kit());
    let mut v = MixView::new(desk.clone());
    assert!(!v.shows_macros());
    click(&mut v, MixView::build_point());
    built(&desk);
    let start = std::time::Instant::now();
    while project.2.load(std::sync::atomic::Ordering::Acquire) == 0 {
        assert!(start.elapsed().as_secs() < 20);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    desk.look();
    v.tick(&MemoryParamHost::new());
    click(&mut v, MixView::page_point(SNARE));
    (v, desk, project)
}

fn drag(v: &mut MixView, at: Point, up: f64) {
    let (host, mods) = (MemoryParamHost::new(), Modifiers::default());
    v.event(&UiEvent::PointerDown { pos: at, button: MouseButton::Left, mods }, &host);
    for k in 1..=10 {
        v.event(&UiEvent::PointerMove { pos: at - (0.0, up * f64::from(k) / 10.0), mods }, &host);
    }
    v.event(&UiEvent::PointerUp { pos: at - (0.0, up), button: MouseButton::Left, mods }, &host);
    v.tick(&host);
}

fn of(project: &common::Fake, effect: &str, name: &str) -> f64 {
    on(project, "SNARE", effect, name)
}

fn on(project: &common::Fake, bus: &str, effect: &str, name: &str) -> f64 {
    let p = project.0.lock().unwrap();
    let id = p.1.iter().find(|t| t.name == bus).expect("bus").id.clone();
    let all = project.4 .0.lock().unwrap();
    *all.iter().find(|(h, _)| matches!(h, mite_plugin::session::Handle::Param { track, effect: e, name: n } if *track == id && *e == effect && *n == name)).expect("setting").1
}

/// Once the hand has been off it for a while.
fn rest(desk: &std::sync::Arc<mite_mix::desk::Desk>) {
    std::thread::sleep(std::time::Duration::from_millis(450));
    desk.look();
}

#[test]
fn a_macro_moves_the_real_settings_in_one_undo_step() {
    let (mut v, desk, project) = mixed();
    assert!(v.shows_macros(), "built, the macros are what there is to do");
    let boards = desk.boards();
    let board = &boards[SNARE];
    assert!(board.stands[..11].iter().all(Option::is_some), "{:?}", board.stands);
    assert!(board.stands[3].unwrap() > 1.0 && board.stands[8].unwrap() > 10.0, "a dial shows what Build did: {:?}", board.stands);
    let (gain, attack) = (of(&project, "Mite EQ", "Band 4 Gain"), of(&project, "Mite Shape", "Band 1 Attack"));
    let from = f64::from(desk.stands((SNARE, 3)).expect("there"));
    assert!((gain - 0.5 - from / 60.0).abs() < 1e-6);
    drag(&mut v, MixView::dial_point(3), 40.0);
    let by = f64::from(desk.stands((SNARE, 3)).expect("there")) - from;
    assert!(by > 2.0);
    assert!((of(&project, "Mite EQ", "Band 4 Gain") - gain - by / 60.0).abs() < 1e-5);
    assert!((of(&project, "Mite Shape", "Band 1 Attack") - attack - 0.35 * by / 36.0).abs() < 1e-5);
    assert!(project.4 .1.lock().unwrap().is_empty());
    rest(&desk);
    desk.look();
    assert_eq!(*project.4 .1.lock().unwrap(), ["Mite Mix: Snare Snap"]);
    // A double click is 0, and 0 is nothing: no boost, no attack.
    v.event(&UiEvent::DoubleClick { pos: MixView::dial_point(3), mods: Modifiers::default() }, &MemoryParamHost::new());
    assert!((of(&project, "Mite EQ", "Band 4 Gain") - 0.5).abs() < 1e-9);
    let left = (of(&project, "Mite Shape", "Band 1 Attack") - 0.5) * 36.0;
    assert!(left < (attack - 0.5) * 36.0 - 0.5, "{left}");
    rest(&desk);
    assert_eq!(project.4 .1.lock().unwrap().len(), 2);
    // A click that moves nothing leaves no step.
    drag(&mut v, MixView::dial_point(0), 0.0);
    rest(&desk);
    assert_eq!(project.4 .1.lock().unwrap().len(), 2);
}

/// The window or the plugin goes while a macro is in the hand: the undo step does not stay open.
#[test]
fn a_macro_in_the_hand_is_let_go_when_the_window_goes() {
    for plugin in [false, true] {
        let (mut v, desk, project) = mixed();
        let (host, mods, pos) = (MemoryParamHost::new(), Modifiers::default(), MixView::dial_point(0));
        v.event(&UiEvent::PointerDown { pos, button: MouseButton::Left, mods }, &host);
        v.event(&UiEvent::PointerMove { pos: pos - (0.0, 20.0), mods }, &host);
        assert!(project.4 .2.load(std::sync::atomic::Ordering::Acquire));
        if plugin { desk.set_host(None) } else { drop(v) }
        assert_eq!(*project.4 .1.lock().unwrap(), ["Mite Mix: Snare Body"]);
    }
}

/// The hand goes from one dial to the next faster than an undo step is made.
#[test]
fn two_macros_in_a_row_are_two_steps() {
    let (mut v, desk, project) = mixed();
    let from = [9, 10].map(|i| desk.stands((SNARE, i)).expect("there"));
    drag(&mut v, MixView::dial_point(9), 20.0);
    drag(&mut v, MixView::dial_point(10), -20.0);
    rest(&desk);
    assert_eq!(*project.4 .1.lock().unwrap(), ["Mite Mix: Snare Smash", "Mite Mix: Snare Room"]);
    assert!(desk.stands((SNARE, 9)).unwrap() > from[0] + 1.0 && desk.stands((SNARE, 10)).unwrap() < from[1] - 1.0);
}

#[test]
fn what_build_did_is_kept_with_the_project() {
    let (_v, desk, project) = mixed();
    drag(&mut MixView::new(desk.clone()), MixView::dial_point(0), 0.0);
    let id = project.0.lock().unwrap().1.iter().find(|t| t.name == "SNARE").expect("bus").id.clone();
    assert_eq!(desk.built().len(), 4, "kick, snare, toms and overheads");
    let h = mite_plugin::session::Handle::Param { track: id, effect: "Mite EQ", name: "Band 2 Gain" };
    let from = desk.stands((SNARE, 0)).expect("body");
    *project.4 .0.lock().unwrap().get_mut(&h).expect("gain") += 3.0 / 60.0;
    let again = std::sync::Arc::new(mite_mix::desk::Desk::default());
    again.set_built(desk.built());
    again.set_host(Some((project.clone(), std::sync::Arc::new(|job| job()))));
    again.look();
    assert!((again.stands((SNARE, 0)).expect("body") - from - 3.0).abs() < 1e-3, "moved by hand while nobody looked");
    assert_eq!(again.built(), desk.built());
}

#[test]
fn rebuild_sets_its_own_tracks_anew_and_nothing_else() {
    let (mut v, desk, project) = mixed();
    assert!(desk.can_rebuild());
    // As an older version left it: no EQ on the snare, and the user has moved a fader and a send.
    let before = {
        let mut p = project.0.lock().unwrap();
        p.0 += 1;
        let snare = p.1.iter_mut().find(|t| t.name == "SNARE").expect("bus");
        snare.effects.retain(|e| !e.0.contains("Mite EQ"));
        p.1.iter_mut().find(|t| t.name == "OH").expect("bus").gain = (0.5, 0.5);
        p.1.clone()
    };
    desk.look();
    v.tick(&MemoryParamHost::new());
    assert!(desk.boards().iter().all(|b| b.kind != SNARE));
    click(&mut v, MixView::rebuild_point());
    built(&desk);
    let change = project.1.lock().unwrap().last().cloned().expect("rebuilt");
    assert_eq!((project.1.lock().unwrap().len(), change.again.len(), change.add.len(), change.sends.len(), change.first.len()), (2, 8, 0, 2, 0), "{}", desk.note());
    assert!(change.again.iter().all(|a| a.gain.is_none()), "a fader was set by hand");
    assert!(change.sends.iter().all(|s| s.2 == 0.0), "what it adds is silent");
    let now = project.0.lock().unwrap().1.clone();
    assert!(before.iter().zip(&now).all(|(a, b)| (&a.name, a.folder, a.gain) == (&b.name, b.folder, b.gain)));
    assert!(now.iter().find(|t| t.name == "SNARE").unwrap().effects.iter().any(|e| e.0.contains("Mite EQ")));
    assert!(desk.note().starts_with("8 tracks set anew"), "{}", desk.note());
}

/// The kick has a page of its own: what is turned there moves the kick and leaves the snare alone.
#[test]
fn the_kick_has_macros_of_its_own() {
    let (mut v, desk, project) = mixed();
    click(&mut v, MixView::page_point(KICK));
    assert!(v.shows_macros());
    let boards = desk.boards();
    assert!(boards[KICK].stands[..11].iter().all(Option::is_some), "{:?}", boards[KICK].stands);
    let snare = boards[SNARE].stands;
    let sub = project.0.lock().unwrap().1.iter().find(|t| t.name == "Kick Sub").expect("mic").id.clone();
    let fader = || *project.4 .0.lock().unwrap().get(&mite_plugin::session::Handle::Fader(sub.clone())).expect("fader");
    let (thump, was) = (on(&project, "KICK", "Mite EQ", "Band 6 Gain"), fader());
    drag(&mut v, MixView::dial_point(1), 30.0);
    drag(&mut v, MixView::dial_point(6), -30.0);
    rest(&desk);
    assert!(on(&project, "KICK", "Mite EQ", "Band 6 Gain") > thump + 0.02 && fader() < was * 0.9);
    assert_eq!(*project.4 .1.lock().unwrap(), ["Mite Mix: Kick Thump", "Mite Mix: Kick Sub"]);
    assert_eq!(desk.boards()[SNARE].stands, snare);
    // All of it to 0: no band does anything, nothing is driven, compressed or sent.
    for i in 0..11 {
        v.event(&UiEvent::DoubleClick { pos: MixView::dial_point(i), mods: Modifiers::default() }, &MemoryParamHost::new());
        rest(&desk);
    }
    for n in 2..=7 {
        assert!((on(&project, "KICK", "Mite EQ", ["", "", "Band 2 Gain", "Band 3 Gain", "Band 4 Gain", "Band 5 Gain", "Band 6 Gain", "Band 7 Gain"][n]) - 0.5).abs() < 1e-9, "band {n}");
    }
    assert!((on(&project, "KICK", "Mite Shape", "Band 1 Attack") - 0.5).abs() < 1e-9 && (on(&project, "KICK", "Mite Shape", "Band 1 Sustain") - 0.5).abs() < 1e-9);
    assert!(on(&project, "KICK", "Mite Sat", "Band 1 Drive") == 0.0 && on(&project, "KICK", "Mite Comp", "Stage 1 Ratio") == 0.0);
}

/// What a hand has set stays when the rest is set anew, and what all drums share with it.
#[test]
fn rebuild_keeps_the_drums_set_by_hand() {
    let (mut v, desk, project) = mixed();
    drag(&mut v, MixView::dial_point(3), 30.0);
    click(&mut v, MixView::page_point(KICK));
    drag(&mut v, MixView::dial_point(1), -30.0);
    rest(&desk);
    assert_eq!(desk.by_hand().len(), 2);
    let bases = desk.built();
    click(&mut v, MixView::rebuild_point());
    built(&desk);
    let change = project.1.lock().unwrap().last().cloned().expect("rebuilt");
    let names: Vec<String> = change.again.iter().map(|a| change.seen[a.track].name.clone()).collect();
    assert_eq!(names, ["TOMS", "OH"]);
    assert!(desk.note().starts_with("2 tracks set anew") && desk.note().contains("KICK, SNARE kept as you set them"), "{}", desk.note());
    for t in ["KICK", "SNARE"] {
        let id = &change.seen.iter().find(|s| s.name == t).expect("bus").id;
        assert_eq!(desk.built()[id], bases[id], "{t}: what Build did is still what it was");
    }
    // With Shift all of it.
    let (pos, mods) = (MixView::rebuild_point(), Modifiers { shift: true, ..Modifiers::default() });
    std::thread::sleep(std::time::Duration::from_millis(1500));
    desk.look();
    v.tick(&MemoryParamHost::new());
    v.event(&UiEvent::PointerDown { pos, button: MouseButton::Left, mods }, &MemoryParamHost::new());
    built(&desk);
    assert_eq!(project.1.lock().unwrap().last().expect("rebuilt").again.len(), 8, "{}", desk.note());
}

#[test]
fn the_toms_have_macros_of_their_own() {
    let (mut v, desk, project) = mixed();
    click(&mut v, MixView::page_point(2));
    let boards = desk.boards();
    assert!(boards[2].stands[..11].iter().all(Option::is_some), "{:?}", boards[2].stands);
    let was = on(&project, "TOMS", "Mite EQ", "Band 6 Gain");
    drag(&mut v, MixView::dial_point(1), 30.0);
    rest(&desk);
    assert!(on(&project, "TOMS", "Mite EQ", "Band 6 Gain") > was + 0.02);
    assert_eq!(*project.4 .1.lock().unwrap(), ["Mite Mix: Toms Body"]);
    assert_eq!((desk.boards()[KICK].stands, desk.boards()[SNARE].stands), (boards[KICK].stands, boards[SNARE].stands));
}

/// The overheads as a whole have a page too; what goes beside them waits silent.
#[test]
fn the_overheads_have_macros_of_their_own() {
    let (mut v, desk, project) = mixed();
    click(&mut v, MixView::page_point(3));
    let boards = desk.boards();
    assert!(boards[3].stands[..10].iter().all(Option::is_some) && boards[3].stands[10].is_none(), "{:?}", boards[3].stands);
    assert_eq!((boards[3].stands[8], boards[3].stands[9]), (Some(0.0), Some(0.0)), "not crushed, not sent");
    let mics = || { let p = project.0.lock().unwrap(); let all = project.4 .0.lock().unwrap(); p.1.iter().filter(|t| t.name.starts_with("OH ")).map(|t| all[&mite_plugin::session::Handle::Fader(t.id.clone())]).collect::<Vec<_>>() };
    let was = mics();
    drag(&mut v, MixView::dial_point(5), 30.0);
    drag(&mut v, MixView::dial_point(8), 30.0);
    rest(&desk);
    assert!(on(&project, "OH", "Mite Shape", "Band 1 Sustain") > 0.52);
    assert!(desk.stands((3, 8)).expect("smash") > 1.0);
    assert_eq!(*project.4 .1.lock().unwrap(), ["Mite Mix: OH Wash", "Mite Mix: OH Smash"]);
    assert_eq!((mics(), desk.boards()[SNARE].stands), (was, boards[SNARE].stands));
}

/// A drum turned by hand before Mite Mix wrote down what Build did to it: it is the user's too.
#[test]
fn rebuild_keeps_a_drum_it_knows_nothing_of() {
    let (mut v, desk, project) = mixed();
    let toms = project.0.lock().unwrap().1.iter().find(|t| t.name == "TOMS").expect("bus").id.clone();
    let mut known = desk.built();
    known.remove(&toms);
    desk.set_built(known.clone());
    assert!(desk.by_hand().is_empty(), "as Build left it: {:?}", desk.boards()[2]);
    click(&mut v, MixView::page_point(2));
    drag(&mut v, MixView::dial_point(2), -17.0);
    rest(&desk);
    assert_eq!(desk.by_hand().len(), 1, "{:?}", desk.boards()[2]);
    click(&mut v, MixView::rebuild_point());
    built(&desk);
    let change = project.1.lock().unwrap().last().cloned().expect("rebuilt");
    let names: Vec<String> = change.again.iter().map(|a| change.seen[a.track].name.clone()).collect();
    assert_eq!(names, ["KICK", "SNARE", "OH"]);
    assert!(desk.note().contains("TOMS kept as you set it"), "{}", desk.note());
}

/// Kit turns a low cut up and down: its dial reads Hz and a double click takes it to where it does nothing.
#[test]
fn kit_goes_up_and_down_in_frequency() {
    use mite_eq_core::params::FREQ;
    let (mut v, desk, project) = mixed();
    click(&mut v, MixView::page_point(3));
    let hz = || f64::from(mite_plugin::log_value(FREQ.min, FREQ.max, on(&project, "OH", "Mite EQ", "Band 1 Frequency")));
    assert!((hz() - 150.0).abs() < 0.1);
    let gain = on(&project, "OH", "Mite EQ", "Band 1 Gain");
    drag(&mut v, MixView::dial_point(0), 30.0);
    rest(&desk);
    assert!(hz() > 180.0 && (hz() - f64::from(desk.stands((3, 0)).expect("there"))).abs() < 0.1, "{}", hz());
    assert_eq!((on(&project, "OH", "Mite EQ", "Band 1 Gain"), on(&project, "OH", "Mite EQ", "Band 2 On")), (gain, 0.0));
    v.event(&UiEvent::DoubleClick { pos: MixView::dial_point(0), mods: Modifiers::default() }, &MemoryParamHost::new());
    rest(&desk);
    assert!((hz() - 20.0).abs() < 0.01, "{}", hz());
}

/// All drums set by hand, the toms by an older build without two of the bands: Rebuild puts those
/// in at 0 and touches nothing else. Then there is nothing left for it, and it says so.
#[test]
fn rebuild_gives_a_kept_drum_the_dials_it_lacks() {
    let (mut v, desk, project) = mixed();
    for page in 0..4 {
        click(&mut v, MixView::page_point(page));
        drag(&mut v, MixView::dial_point(2), -17.0);
        rest(&desk);
    }
    assert_eq!(desk.by_hand().len(), 4);
    assert!(!desk.has_to_rebuild());
    let toms = project.0.lock().unwrap().1.iter().find(|t| t.name == "TOMS").expect("bus").id.clone();
    let at = |name| mite_plugin::session::Handle::Param { track: toms.clone(), effect: "Mite EQ", name };
    for (name, v) in [("Band 6 On", 0.0), ("Band 7 On", 0.0), ("Band 6 Gain", 0.7), ("Band 6 Frequency", 0.9)] {
        project.4 .0.lock().unwrap().insert(at(name), v);
    }
    project.0.lock().unwrap().0 += 1;
    desk.look();
    v.tick(&MemoryParamHost::new());
    assert_eq!((desk.boards()[2].stands[1], desk.boards()[2].stands[3]), (None, None));
    assert!(desk.has_to_rebuild());
    let before = project.4 .0.lock().unwrap().clone();
    let builds = project.1.lock().unwrap().len();
    click(&mut v, MixView::rebuild_point());
    built(&desk);
    assert_eq!(project.1.lock().unwrap().len(), builds + 1);
    let change = project.1.lock().unwrap().last().cloned().expect("filled");
    assert!(change.again.is_empty() && change.add.is_empty() && change.sends.is_empty() && change.first.is_empty());
    let after = project.4 .0.lock().unwrap().clone();
    let moved: Vec<_> = after.iter().filter(|(h, v)| before.get(h) != Some(v)).map(|(h, _)| h.clone()).collect();
    assert!(moved.iter().all(|h| matches!(h, mite_plugin::session::Handle::Param { track, name, .. } if *track == toms && (name.starts_with("Band 6") || name.starts_with("Band 7")))), "{moved:?}");
    assert!(desk.note().contains("TOMS has Body and Knock now, at 0"), "{}", desk.note());
    std::thread::sleep(std::time::Duration::from_millis(1500));
    desk.look();
    assert_eq!((desk.boards()[2].stands[1], desk.boards()[2].stands[3]), (Some(0.0), Some(0.0)));
    assert!(!desk.has_to_rebuild());
    v.tick(&MemoryParamHost::new());
    click(&mut v, MixView::rebuild_point());
    built(&desk);
    assert_eq!(project.1.lock().unwrap().len(), builds + 1);
    assert_eq!(desk.note(), mite_mix::desk::NOTHING);
}

fn key(v: &mut MixView, key: mite_ui::Key) {
    v.event(&UiEvent::KeyDown { key, mods: Modifiers::default() }, &MemoryParamHost::new());
}

/// All that is set on what was built, by names instead of REAPER's ids.
fn all_set(project: &common::Fake) -> std::collections::BTreeMap<String, f64> {
    use mite_plugin::session::Handle;
    let p = project.0.lock().unwrap();
    let name = |id: &str| p.1.iter().find(|t| t.id == id).map_or_else(String::new, |t| t.name.clone());
    project.4 .0.lock().unwrap().iter().filter(|(h, _)| !matches!(h, Handle::Param { effect: "Mite Kit", .. })).map(|(h, v)| (match h {
        Handle::Param { track, effect, name: n } => format!("{} {effect} {n}", name(track)),
        Handle::Fader(t) => format!("{} fader", name(t)),
        Handle::Pan(t) => format!("{} pan", name(t)),
        Handle::Send(a, b) => format!("{} > {}", name(a), name(b)),
    }, *v)).collect()
}

fn differs(a: &std::collections::BTreeMap<String, f64>, b: &std::collections::BTreeMap<String, f64>) -> Vec<String> {
    let all: std::collections::BTreeSet<&String> = a.keys().chain(b.keys()).collect();
    all.into_iter().filter(|k| match (a.get(*k), b.get(*k)) { (Some(a), Some(b)) => (a - b).abs() > 1e-9, (Some(v), None) | (None, Some(v)) => !(k.ends_with("pan") && *v == 0.0), _ => false }).cloned().collect()
}

/// A sound kept in one project is there again in the same one after everything was turned, and in
/// a new one with its first Build.
#[test]
fn a_kept_sound_comes_back_here_and_in_a_new_project() {
    use mite_plugin::session::Handle;
    let dir = std::env::temp_dir().join(format!("mite-mix-sounds-{}", std::process::id()));
    let (mut v, desk, project) = mixed();
    desk.keep_sounds_in(dir.clone());
    for page in 0..4 {
        click(&mut v, MixView::page_point(page));
        for i in [0, 2, 6, 8, 9] {
            drag(&mut v, MixView::dial_point(i), 13.0 + 3.0 * i as f64);
            rest(&desk);
        }
    }
    let id = |name: &str| project.0.lock().unwrap().1.iter().find(|t| t.name == name).expect("there").id.clone();
    project.4 .0.lock().unwrap().extend([(Handle::Pan(id("Rack")), -0.4), (Handle::Fader(id("DRUM FAT")), 0.7), (Handle::Fader(id("SN Top")), 1.3)]);
    let wanted = all_set(&project);

    // Kept by typing a name.
    click(&mut v, MixView::sound_point());
    let save = v.sound_row_point(0).expect("open");
    click(&mut v, save);
    (0..28).for_each(|_| key(&mut v, mite_ui::Key::Backspace));
    "Big: kit".chars().for_each(|c| key(&mut v, mite_ui::Key::Character(c)));
    key(&mut v, mite_ui::Key::Enter);
    assert_eq!(desk.sounds(), ["Big_ kit"]);
    assert_eq!(desk.sound(), Some(("Big_ kit".into(), false)), "{}", desk.note());

    // Turned away from it and back.
    drag(&mut v, MixView::dial_point(1), -20.0);
    rest(&desk);
    assert!(!differs(&wanted, &all_set(&project)).is_empty());
    assert_eq!(desk.sound(), Some(("Big_ kit".into(), true)));
    let by_hand = desk.by_hand().len();
    click(&mut v, MixView::sound_point());
    let first = v.sound_row_point(1).expect("open");
    click(&mut v, first);
    built(&desk);
    assert_eq!(differs(&wanted, &all_set(&project)), Vec::<String>::new());
    assert_eq!(desk.by_hand().len(), by_hand);

    // A new project: what Build adds has it, whatever it measured.
    let (new, other) = common::playing(&BARE, common::kit());
    new.keep_sounds_in(dir.clone());
    let mut v = MixView::new(new.clone());
    click(&mut v, MixView::sound_point());
    let first = v.sound_row_point(1).expect("open");
    click(&mut v, first);
    assert!(other.1.lock().unwrap().is_empty(), "nothing is built before Build is pressed");
    assert_eq!(new.note(), "Build starts from Big_ kit");
    click(&mut v, MixView::build_point());
    built(&new);
    assert_eq!(differs(&wanted, &all_set(&other)), Vec::<String>::new(), "{}", new.note());
    assert!(new.note().contains("sound: Big_ kit"), "{}", new.note());
    assert!(other.1.lock().unwrap()[0].add.iter().all(|a| a.effects.iter().all(|e| e.set.is_empty() && e.heard.is_none())), "parameters on their way would come after the state");

    // Two of a name kept, one here: neither's pan is taken.
    let id = |name: &str| project.0.lock().unwrap().1.iter().find(|t| t.name == name).expect("there").id.clone();
    for (name, pan) in [("OH L", -1.0), ("OH R", 1.0)] {
        project.4 .0.lock().unwrap().insert(Handle::Pan(id(name)), pan);
    }
    project.0.lock().unwrap().1.iter_mut().find(|t| t.name == "OH R").expect("there").name = "OH L".into();
    project.0.lock().unwrap().0 += 1;
    std::thread::sleep(std::time::Duration::from_millis(1500));
    desk.keep("Twins");
    assert_eq!(desk.note(), "Twins is kept");
    let (fourth, other) = desk_with(&BARE, &dir);
    fourth.load(fourth.picture(), "Twins");
    fourth.build(fourth.picture());
    built(&fourth);
    let now = all_set(&other);
    assert!(["OH L pan", "OH R pan"].iter().all(|k| !now.contains_key(*k)), "{now:?}");

    // Microphones called something else: by which one they are.
    let mut names = BARE;
    (names[2], names[4], names[6]) = ("BD sub", "Snare bottom", "Floor tom");
    let (third, other) = desk_with(&names, &dir);
    third.load(third.picture(), "Big_ kit");
    third.build(third.picture());
    built(&third);
    let now = all_set(&other);
    for (here, there) in [("BD sub", "Kick Sub"), ("Snare bottom", "SN Bot"), ("Floor tom", "Floor")] {
        assert!((now[&format!("{here} fader")] - wanted[&format!("{there} fader")]).abs() < 1e-9, "{here}");
    }
    std::fs::remove_dir_all(dir).expect("ours");
}

fn desk_with(names: &[&str], dir: &std::path::Path) -> (std::sync::Arc<mite_mix::desk::Desk>, std::sync::Arc<common::Fake>) {
    let (d, p) = desk(names);
    d.keep_sounds_in(dir.to_owned());
    (d, p)
}

/// What is no sound of ours is said to be none, and changes nothing.
#[test]
fn a_broken_sound_changes_nothing() {
    let dir = std::env::temp_dir().join(format!("mite-mix-broken-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temporary");
    std::fs::write(dir.join("Half.json"), "{\"plugin\":\"Mite Mix\",").expect("written");
    let (d, project) = desk_with(&BARE, &dir);
    d.load(d.picture(), "Half");
    assert_eq!((d.note().as_str(), d.sound(), project.1.lock().unwrap().len()), ("Half cannot be read", None, 0));
    std::fs::remove_dir_all(dir).expect("ours");
}
