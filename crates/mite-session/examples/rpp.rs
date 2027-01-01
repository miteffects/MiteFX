//! Reads a REAPER project file (never writes it) and prints what MiteMix takes each track for and
//! what it would add: `cargo run -p mite-session --example rpp -- song.rpp [bare]`. With `bare` only the
//! recorded tracks count, as if they had just been imported.

use mite_session::{plan, recognise, Place, Track};

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("a project file");
    let bare = args.next().is_some_and(|a| a == "bare");
    let text = String::from_utf8_lossy(&std::fs::read(path).expect("readable")).into_owned();
    let (mut tracks, mut items): (Vec<Track>, Vec<usize>) = (Vec::new(), Vec::new());
    let (mut folders, mut depth, mut in_track): (Vec<usize>, usize, Option<usize>) = (Vec::new(), 0, None);
    for line in text.lines().map(str::trim) {
        if line.starts_with('<') {
            depth += 1;
            if line.starts_with("<TRACK") {
                in_track = Some(depth);
                tracks.push(Track { name: String::new(), folder: folders.last().copied(), is_folder: false, is_return: false, is: None, has_kit: false, effects: Vec::new() });
                items.push(0);
            } else if line.starts_with("<ITEM") && in_track.is_some() {
                *items.last_mut().unwrap() += 1;
            }
        } else if line == ">" {
            if in_track == Some(depth) {
                in_track = None;
            }
            depth = depth.saturating_sub(1);
        } else if in_track == Some(depth) {
            let at = tracks.len() - 1;
            if let Some(name) = line.strip_prefix("NAME ") {
                tracks[at].name = name.trim_matches('"').to_owned();
            } else if line.starts_with("AUXRECV ") {
                tracks[at].is_return = true;
            } else if let Some(step) = line.strip_prefix("ISBUS ").and_then(|l| l.split(' ').nth(1)?.parse::<i32>().ok()) {
                if step > 0 {
                    tracks[at].is_folder = true;
                    folders.push(at);
                }
                for _ in step..0 {
                    folders.pop();
                }
            }
        }
    }
    for i in 0..tracks.len() {
        let (mut around, mut f) = (Vec::new(), tracks[i].folder);
        while let Some(k) = f {
            around.push(tracks[k].name.clone());
            f = tracks[k].folder;
        }
        let around: Vec<&str> = if bare { Vec::new() } else { around.iter().map(String::as_str).collect() };
        tracks[i].is = recognise(&tracks[i].name, &around);
    }
    if bare {
        let mut recorded = items.iter().map(|n| *n > 0);
        tracks.retain(|_| recorded.next().unwrap());
        tracks.iter_mut().for_each(|t| t.folder = None);
    }
    for (i, t) in tracks.iter().enumerate() {
        let is = t.is.map_or("?".to_owned(), |g| format!("{:?}{}{}", g.part, g.mic.map_or(String::new(), |m| format!(" {m:?}")), if g.sure { "" } else { "  (ask)" }));
        println!("{i:3} {:<22} {}{is}", t.name, if t.is_folder { "[folder] " } else if t.is_return { "[return] " } else { "" });
    }
    let p = plan(&tracks);
    let name = |place: Place| match place {
        Place::Old(i) => tracks[i].name.clone(),
        Place::New(i) => p.new[i].name.to_owned(),
    };
    println!("\nadds {}", if p.new.is_empty() { "nothing" } else { "" });
    for t in &p.new {
        println!("  {:<10} in {:<8} holds {:?}  {}", t.name, t.folder.map_or("-".to_owned(), name), t.holds.iter().map(|i| &tracks[*i].name).collect::<Vec<_>>(), t.chain.effects().join(" > "));
    }
    for s in &p.sends {
        println!("  {} -> {}", name(s.from), name(s.to));
    }
}
