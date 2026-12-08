//! Offline opening-name lookup by SAN move prefix.
//!
//! CONTRACT (other modules depend on this signature; do not change it):
//! `opening_name(sans)` returns the most specific (longest-prefix) known
//! opening name for a SAN move sequence starting from the initial position,
//! together with how many plies of `sans` that name covers.

/// Longest-prefix opening name for a SAN sequence from the start position.
/// Returns `(name, plies_matched)`; `None` when nothing matches.
pub fn opening_name(sans: &[&str]) -> Option<(&'static str, usize)> {
    let _ = sans;
    None
}
