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
    assert_eq!(names(&project), ["Click", "DRUMS", "KICK", "Kick In", "Kick Sub", "SNARE", "SN Top", "SN Bot", "TOMS", "Rack", "Floor", "HH", "OH", "OH L", "OH R", "DRUM FAT", "DRUM SHORT", "DRUM LONG", "Bass DI", "GTR L", "GTR R", "Mark", "Lead Vox", "BGV 1"]);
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
    project.close();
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
