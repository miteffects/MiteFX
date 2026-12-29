//! Prints the parameter manifest, to bless `tests/golden/mite_organ.params.txt` after a
//! deliberate, migrated parameter change:
//!
//!     cargo run -p mite_organ --example manifest > tests/golden/mite_organ.params.txt

fn main() {
    print!("{}", mite_organ::params::manifest());
}
