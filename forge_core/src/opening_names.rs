//! Offline opening-name lookup by SAN move prefix.
//!
//! CONTRACT (other modules depend on this signature; do not change it):
//! `opening_name(sans)` returns the most specific (longest-prefix) known
//! opening name for a SAN move sequence starting from the initial position,
//! together with how many plies of `sans` that name covers.
//!
//! The table stores each line as a space-separated SAN string. Check/mate
//! marks (`+`, `#`) are ignored on both sides when matching.

/// Longest-prefix opening name for a SAN sequence from the start position.
/// Returns `(name, plies_matched)`; `None` when nothing matches.
pub fn opening_name(sans: &[&str]) -> Option<(&'static str, usize)> {
    let mut best: Option<(&'static str, usize)> = None;
    for &(line, name) in TABLE {
        let mut n = 0usize;
        let mut ok = true;
        for (i, mv) in line.split_ascii_whitespace().enumerate() {
            match sans.get(i) {
                Some(s) if norm(s) == norm(mv) => n = i + 1,
                _ => {
                    ok = false;
                    break;
                }
            }
        }
        if ok && n > best.map_or(0, |(_, b)| b) {
            best = Some((name, n));
        }
    }
    best
}

fn norm(s: &str) -> &str {
    s.trim_end_matches(['+', '#'])
}

/// (space-separated SAN line from the initial position, Lichess-style name).
const TABLE: &[(&str, &str)] = &[
    // ---------------------------------------------------------------- 1.e4 e5
    ("e4", "King's Pawn Game"),
    ("e4 e5", "King's Pawn Game"),
    ("e4 e5 Nf3", "King's Knight Opening"),
    ("e4 e5 Nf3 Nc6", "King's Knight Opening: Normal Variation"),
    ("e4 e5 Nf3 d5", "Elephant Gambit"),
    ("e4 e5 Nf3 f5", "Latvian Gambit"),
    ("e4 e5 Nf3 f6", "Damiano Defense"),
    // Petrov / Russian
    ("e4 e5 Nf3 Nf6", "Russian Game"),
    ("e4 e5 Nf3 Nf6 Nxe5", "Russian Game"),
    ("e4 e5 Nf3 Nf6 Nxe5 Nc6", "Russian Game: Stafford Gambit"),
    ("e4 e5 Nf3 Nf6 Nxe5 d6", "Russian Game"),
    (
        "e4 e5 Nf3 Nf6 Nxe5 d6 Nxf7",
        "Russian Game: Cochrane Gambit",
    ),
    (
        "e4 e5 Nf3 Nf6 Nxe5 d6 Nf3 Nxe4",
        "Russian Game: Classical Attack",
    ),
    ("e4 e5 Nf3 Nf6 d4", "Russian Game: Modern Attack"),
    ("e4 e5 Nf3 Nf6 Nc3", "Russian Game: Three Knights Game"),
    // Philidor
    ("e4 e5 Nf3 d6", "Philidor Defense"),
    ("e4 e5 Nf3 d6 d4 Nd7", "Philidor Defense: Hanham Variation"),
    // Ponziani
    ("e4 e5 Nf3 Nc6 c3", "Ponziani Opening"),
    // Three Knights / Four Knights
    ("e4 e5 Nf3 Nc6 Nc3", "Three Knights Opening"),
    ("e4 e5 Nf3 Nc6 Nc3 Nf6", "Four Knights Game"),
    (
        "e4 e5 Nf3 Nc6 Nc3 Nf6 Bb5",
        "Four Knights Game: Spanish Variation",
    ),
    (
        "e4 e5 Nf3 Nc6 Nc3 Nf6 Bb5 Nd4",
        "Four Knights Game: Rubinstein Countergambit",
    ),
    (
        "e4 e5 Nf3 Nc6 Nc3 Nf6 Bb5 Bb4",
        "Four Knights Game: Symmetrical Variation",
    ),
    (
        "e4 e5 Nf3 Nc6 Nc3 Nf6 d4",
        "Four Knights Game: Scotch Variation",
    ),
    (
        "e4 e5 Nf3 Nc6 Nc3 Nf6 Bc4",
        "Four Knights Game: Italian Variation",
    ),
    (
        "e4 e5 Nf3 Nc6 Nc3 Nf6 Nxe5",
        "Four Knights Game: Halloween Gambit",
    ),
    // Scotch
    ("e4 e5 Nf3 Nc6 d4", "Scotch Game"),
    ("e4 e5 Nf3 Nc6 d4 exd4", "Scotch Game"),
    ("e4 e5 Nf3 Nc6 d4 exd4 Nxd4", "Scotch Game"),
    (
        "e4 e5 Nf3 Nc6 d4 exd4 Nxd4 Nf6",
        "Scotch Game: Schmidt Variation",
    ),
    (
        "e4 e5 Nf3 Nc6 d4 exd4 Nxd4 Bc5",
        "Scotch Game: Classical Variation",
    ),
    (
        "e4 e5 Nf3 Nc6 d4 exd4 Nxd4 Qh4",
        "Scotch Game: Steinitz Variation",
    ),
    ("e4 e5 Nf3 Nc6 d4 exd4 Bc4", "Scotch Game: Scotch Gambit"),
    ("e4 e5 Nf3 Nc6 d4 exd4 c3", "Scotch Game: Goring Gambit"),
    // Italian / Two Knights / Evans
    ("e4 e5 Nf3 Nc6 Bc4", "Italian Game"),
    ("e4 e5 Nf3 Nc6 Bc4 Be7", "Hungarian Defense"),
    (
        "e4 e5 Nf3 Nc6 Bc4 Nd4",
        "Italian Game: Blackburne Shilling Gambit",
    ),
    ("e4 e5 Nf3 Nc6 Bc4 Bc5", "Italian Game: Giuoco Piano"),
    (
        "e4 e5 Nf3 Nc6 Bc4 Bc5 c3 Nf6 d3",
        "Italian Game: Giuoco Pianissimo",
    ),
    ("e4 e5 Nf3 Nc6 Bc4 Bc5 b4", "Italian Game: Evans Gambit"),
    (
        "e4 e5 Nf3 Nc6 Bc4 Bc5 b4 Bxb4",
        "Italian Game: Evans Gambit Accepted",
    ),
    (
        "e4 e5 Nf3 Nc6 Bc4 Bc5 b4 Bb6",
        "Italian Game: Evans Gambit Declined",
    ),
    ("e4 e5 Nf3 Nc6 Bc4 Nf6", "Italian Game: Two Knights Defense"),
    (
        "e4 e5 Nf3 Nc6 Bc4 Nf6 Ng5",
        "Italian Game: Two Knights Defense, Knight Attack",
    ),
    (
        "e4 e5 Nf3 Nc6 Bc4 Nf6 Ng5 Bc5",
        "Italian Game: Two Knights Defense, Traxler Counterattack",
    ),
    (
        "e4 e5 Nf3 Nc6 Bc4 Nf6 Ng5 d5 exd5 Na5",
        "Italian Game: Two Knights Defense, Polerio Defense",
    ),
    (
        "e4 e5 Nf3 Nc6 Bc4 Nf6 Ng5 d5 exd5 Nxd5",
        "Italian Game: Two Knights Defense",
    ),
    (
        "e4 e5 Nf3 Nc6 Bc4 Nf6 Ng5 d5 exd5 Nxd5 Nxf7",
        "Italian Game: Two Knights Defense, Fried Liver Attack",
    ),
    (
        "e4 e5 Nf3 Nc6 Bc4 Nf6 d4 exd4 O-O Bc5",
        "Italian Game: Two Knights Defense, Max Lange Attack",
    ),
    (
        "e4 e5 Nf3 Nc6 Bc4 Nf6 d4 exd4 O-O Bc5 e5",
        "Italian Game: Two Knights Defense, Max Lange Attack",
    ),
    // Ruy Lopez
    ("e4 e5 Nf3 Nc6 Bb5", "Ruy Lopez"),
    ("e4 e5 Nf3 Nc6 Bb5 a6", "Ruy Lopez: Morphy Defense"),
    ("e4 e5 Nf3 Nc6 Bb5 a6 Bxc6", "Ruy Lopez: Exchange Variation"),
    ("e4 e5 Nf3 Nc6 Bb5 a6 Ba4 Nf6", "Ruy Lopez: Morphy Defense"),
    (
        "e4 e5 Nf3 Nc6 Bb5 a6 Ba4 Nf6 O-O Nxe4",
        "Ruy Lopez: Open Variation",
    ),
    (
        "e4 e5 Nf3 Nc6 Bb5 a6 Ba4 Nf6 O-O Be7",
        "Ruy Lopez: Closed Variation",
    ),
    (
        "e4 e5 Nf3 Nc6 Bb5 a6 Ba4 Nf6 O-O Be7 Re1 b5 Bb3 d6 c3 O-O",
        "Ruy Lopez: Closed Variation, Main Line",
    ),
    (
        "e4 e5 Nf3 Nc6 Bb5 a6 Ba4 Nf6 O-O Be7 Re1 b5 Bb3 O-O c3 d5",
        "Ruy Lopez: Marshall Attack",
    ),
    (
        "e4 e5 Nf3 Nc6 Bb5 a6 Ba4 Nf6 O-O Be7 Re1 b5 Bb3 d6 c3 O-O h3 Na5",
        "Ruy Lopez: Closed Variation, Chigorin Defense",
    ),
    (
        "e4 e5 Nf3 Nc6 Bb5 a6 Ba4 Nf6 O-O Be7 Re1 b5 Bb3 d6 c3 O-O h3 Nb8",
        "Ruy Lopez: Closed Variation, Breyer Defense",
    ),
    (
        "e4 e5 Nf3 Nc6 Bb5 a6 Ba4 Nf6 O-O Be7 Re1 b5 Bb3 d6 c3 O-O h3 Bb7 d4 Re8",
        "Ruy Lopez: Closed Variation, Zaitsev System",
    ),
    ("e4 e5 Nf3 Nc6 Bb5 Nf6", "Ruy Lopez: Berlin Defense"),
    (
        "e4 e5 Nf3 Nc6 Bb5 Nf6 O-O Nxe4 d4 Nd6 Bxc6 dxc6 dxe5 Nf5 Qxd8+ Kxd8",
        "Ruy Lopez: Berlin Defense, Berlin Wall",
    ),
    ("e4 e5 Nf3 Nc6 Bb5 f5", "Ruy Lopez: Schliemann Defense"),
    ("e4 e5 Nf3 Nc6 Bb5 Bc5", "Ruy Lopez: Classical Defense"),
    ("e4 e5 Nf3 Nc6 Bb5 d6", "Ruy Lopez: Steinitz Defense"),
    ("e4 e5 Nf3 Nc6 Bb5 Nge7", "Ruy Lopez: Cozio Defense"),
    ("e4 e5 Nf3 Nc6 Bb5 Nd4", "Ruy Lopez: Bird Variation"),
    // King's Gambit
    ("e4 e5 f4", "King's Gambit"),
    ("e4 e5 f4 exf4", "King's Gambit Accepted"),
    ("e4 e5 f4 exf4 Nf3", "King's Gambit Accepted"),
    (
        "e4 e5 f4 exf4 Nf3 g5",
        "King's Gambit Accepted: Kieseritzky Gambit",
    ),
    (
        "e4 e5 f4 exf4 Nf3 d6",
        "King's Gambit Accepted: Fischer Defense",
    ),
    (
        "e4 e5 f4 exf4 Nf3 Be7",
        "King's Gambit Accepted: Cunningham Defense",
    ),
    (
        "e4 e5 f4 exf4 Nf3 Nf6",
        "King's Gambit Accepted: Schallopp Defense",
    ),
    (
        "e4 e5 f4 exf4 Nf3 g5 Bc4 g4 O-O",
        "King's Gambit Accepted: Muzio Gambit",
    ),
    (
        "e4 e5 f4 exf4 Nf3 g5 h4 g4 Ne5",
        "King's Gambit Accepted: Kieseritzky Gambit",
    ),
    (
        "e4 e5 f4 exf4 Nf3 g5 h4 g4 Ng5",
        "King's Gambit Accepted: Allgaier Gambit",
    ),
    (
        "e4 e5 f4 exf4 Bc4",
        "King's Gambit Accepted: Bishop's Gambit",
    ),
    (
        "e4 e5 f4 d5",
        "King's Gambit Declined: Falkbeer Countergambit",
    ),
    (
        "e4 e5 f4 Bc5",
        "King's Gambit Declined: Classical Variation",
    ),
    // Other 2nd moves
    ("e4 e5 d4", "Center Game"),
    ("e4 e5 d4 exd4", "Center Game"),
    ("e4 e5 d4 exd4 c3", "Danish Gambit"),
    ("e4 e5 Bc4", "Bishop's Opening"),
    ("e4 e5 Bc4 Nf6", "Bishop's Opening: Berlin Defense"),
    ("e4 e5 Bc4 Bc5", "Bishop's Opening: Classical Variation"),
    ("e4 e5 Nc3", "Vienna Game"),
    ("e4 e5 Nc3 Nc6", "Vienna Game: Max Lange Defense"),
    ("e4 e5 Nc3 Nf6", "Vienna Game"),
    ("e4 e5 Nc3 Nf6 f4", "Vienna Game: Vienna Gambit"),
    ("e4 e5 Nc3 Nf6 g3", "Vienna Game: Mieses Variation"),
    (
        "e4 e5 Nc3 Nf6 Bc4 Nxe4",
        "Vienna Game: Frankenstein-Dracula Variation",
    ),
    // d4 e5 Englund
    ("d4 e5", "Englund Gambit"),
    ("d4 e5 dxe5 Nc6", "Englund Gambit"),
    // ---------------------------------------------------------------- Semi-open
    // Sicilian
    ("e4 c5", "Sicilian Defense"),
    ("e4 c5 Nf3", "Sicilian Defense"),
    ("e4 c5 Nf3 d6", "Sicilian Defense"),
    ("e4 c5 Nf3 d6 Bb5+", "Sicilian Defense: Moscow Variation"),
    (
        "e4 c5 Nf3 d6 d4 cxd4 Nxd4 Nf6 Nc3 a6",
        "Sicilian Defense: Najdorf Variation",
    ),
    (
        "e4 c5 Nf3 d6 d4 cxd4 Nxd4 Nf6 Nc3 a6 Bg5 e6 f4 Qb6 Qd2 Qxb2",
        "Sicilian Defense: Najdorf Variation, Poisoned Pawn Variation",
    ),
    (
        "e4 c5 Nf3 d6 d4 cxd4 Nxd4 Nf6 Nc3 g6",
        "Sicilian Defense: Dragon Variation",
    ),
    (
        "e4 c5 Nf3 d6 d4 cxd4 Nxd4 Nf6 Nc3 g6 Be3 Bg7 f3",
        "Sicilian Defense: Dragon Variation, Yugoslav Attack",
    ),
    (
        "e4 c5 Nf3 d6 d4 cxd4 Nxd4 Nf6 Nc3 e6",
        "Sicilian Defense: Scheveningen Variation",
    ),
    (
        "e4 c5 Nf3 d6 d4 cxd4 Nxd4 Nf6 Nc3 Nc6 Bg5",
        "Sicilian Defense: Richter-Rauzer Variation",
    ),
    ("e4 c5 Nf3 Nc6", "Sicilian Defense: Old Sicilian"),
    (
        "e4 c5 Nf3 Nc6 Bb5",
        "Sicilian Defense: Nyezhmetdinov-Rossolimo Attack",
    ),
    (
        "e4 c5 Nf3 Nc6 d4 cxd4 Nxd4 g6",
        "Sicilian Defense: Accelerated Dragon",
    ),
    (
        "e4 c5 Nf3 Nc6 d4 cxd4 Nxd4 g6 c4",
        "Sicilian Defense: Accelerated Dragon, Maroczy Bind",
    ),
    (
        "e4 c5 Nf3 Nc6 d4 cxd4 Nxd4 e5",
        "Sicilian Defense: Kalashnikov Variation",
    ),
    (
        "e4 c5 Nf3 Nc6 d4 cxd4 Nxd4 Nf6 Nc3 e5",
        "Sicilian Defense: Lasker-Pelikan Variation",
    ),
    (
        "e4 c5 Nf3 Nc6 d4 cxd4 Nxd4 Nf6 Nc3 e5 Ndb5 d6",
        "Sicilian Defense: Lasker-Pelikan Variation",
    ),
    (
        "e4 c5 Nf3 Nc6 d4 cxd4 Nxd4 Nf6 Nc3 e5 Ndb5 d6 Bg5 a6 Na3 b5",
        "Sicilian Defense: Lasker-Pelikan Variation, Sveshnikov Variation",
    ),
    ("e4 c5 Nf3 e6", "Sicilian Defense: French Variation"),
    (
        "e4 c5 Nf3 e6 d4 cxd4 Nxd4 Nc6",
        "Sicilian Defense: Taimanov Variation",
    ),
    (
        "e4 c5 Nf3 e6 d4 cxd4 Nxd4 a6",
        "Sicilian Defense: Kan Variation",
    ),
    ("e4 c5 c3", "Sicilian Defense: Alapin Variation"),
    ("e4 c5 d4 cxd4 c3", "Sicilian Defense: Smith-Morra Gambit"),
    ("e4 c5 b4", "Sicilian Defense: Wing Gambit"),
    ("e4 c5 Nc3", "Sicilian Defense: Closed"),
    ("e4 c5 Nc3 Nc6 g3", "Sicilian Defense: Closed"),
    ("e4 c5 Nc3 Nc6 f4", "Sicilian Defense: Grand Prix Attack"),
    // French
    ("e4 e6", "French Defense"),
    ("e4 e6 d3", "French Defense: King's Indian Attack"),
    ("e4 e6 d4 d5", "French Defense"),
    ("e4 e6 d4 d5 e5", "French Defense: Advance Variation"),
    (
        "e4 e6 d4 d5 exd5 exd5",
        "French Defense: Exchange Variation",
    ),
    ("e4 e6 d4 d5 Nd2", "French Defense: Tarrasch Variation"),
    ("e4 e6 d4 d5 Nc3", "French Defense: Paulsen Attack"),
    ("e4 e6 d4 d5 Nc3 Nf6", "French Defense: Classical Variation"),
    (
        "e4 e6 d4 d5 Nc3 Nf6 e5 Nfd7",
        "French Defense: Steinitz Variation",
    ),
    (
        "e4 e6 d4 d5 Nc3 Nf6 Bg5 dxe4",
        "French Defense: Burn Variation",
    ),
    (
        "e4 e6 d4 d5 Nc3 Nf6 Bg5 Bb4",
        "French Defense: MacCutcheon Variation",
    ),
    ("e4 e6 d4 d5 Nc3 Bb4", "French Defense: Winawer Variation"),
    (
        "e4 e6 d4 d5 Nc3 Bb4 e5",
        "French Defense: Winawer Variation, Advance Variation",
    ),
    (
        "e4 e6 d4 d5 Nc3 dxe4",
        "French Defense: Rubinstein Variation",
    ),
    // Caro-Kann
    ("e4 c6", "Caro-Kann Defense"),
    ("e4 c6 d4 d5", "Caro-Kann Defense"),
    ("e4 c6 d4 d5 e5", "Caro-Kann Defense: Advance Variation"),
    (
        "e4 c6 d4 d5 exd5 cxd5",
        "Caro-Kann Defense: Exchange Variation",
    ),
    (
        "e4 c6 d4 d5 exd5 cxd5 c4",
        "Caro-Kann Defense: Panov Attack",
    ),
    ("e4 c6 d4 d5 f3", "Caro-Kann Defense: Fantasy Variation"),
    (
        "e4 c6 d4 d5 Nc3 dxe4 Nxe4",
        "Caro-Kann Defense: Classical Variation",
    ),
    (
        "e4 c6 d4 d5 Nc3 dxe4 Nxe4 Bf5",
        "Caro-Kann Defense: Classical Variation",
    ),
    (
        "e4 c6 d4 d5 Nc3 dxe4 Nxe4 Nd7",
        "Caro-Kann Defense: Karpov Variation",
    ),
    (
        "e4 c6 d4 d5 Nc3 dxe4 Nxe4 Nf6 Nxf6+ gxf6",
        "Caro-Kann Defense: Bronstein-Larsen Variation",
    ),
    ("e4 c6 Nc3 d5 Nf3", "Caro-Kann Defense: Two Knights Attack"),
    // Scandinavian
    ("e4 d5", "Scandinavian Defense"),
    ("e4 d5 exd5 Qxd5", "Scandinavian Defense"),
    ("e4 d5 exd5 Qxd5 Nc3", "Scandinavian Defense: Main Line"),
    ("e4 d5 exd5 Nf6", "Scandinavian Defense: Modern Variation"),
    (
        "e4 d5 exd5 Nf6 d4 Bg4",
        "Scandinavian Defense: Portuguese Gambit",
    ),
    (
        "e4 d5 exd5 Nf6 c4 e6",
        "Scandinavian Defense: Icelandic-Palme Gambit",
    ),
    // Alekhine
    ("e4 Nf6", "Alekhine Defense"),
    ("e4 Nf6 e5 Nd5", "Alekhine Defense"),
    (
        "e4 Nf6 e5 Nd5 c4 Nb6 c5",
        "Alekhine Defense: Chase Variation",
    ),
    ("e4 Nf6 e5 Nd5 d4 d6", "Alekhine Defense: Modern Variation"),
    (
        "e4 Nf6 e5 Nd5 d4 d6 Nf3",
        "Alekhine Defense: Modern Variation",
    ),
    (
        "e4 Nf6 e5 Nd5 d4 d6 c4 Nb6 f4",
        "Alekhine Defense: Four Pawns Attack",
    ),
    (
        "e4 Nf6 e5 Nd5 d4 d6 c4 Nb6 exd6",
        "Alekhine Defense: Exchange Variation",
    ),
    // Pirc / Modern / others
    ("e4 d6", "Pirc Defense"),
    ("e4 d6 d4 Nf6 Nc3", "Pirc Defense"),
    ("e4 d6 d4 Nf6 Nc3 g6", "Pirc Defense"),
    ("e4 d6 d4 Nf6 Nc3 g6 f4", "Pirc Defense: Austrian Attack"),
    (
        "e4 d6 d4 Nf6 Nc3 g6 Nf3",
        "Pirc Defense: Classical Variation",
    ),
    ("e4 g6", "Modern Defense"),
    ("e4 g6 d4 Bg7", "Modern Defense"),
    ("e4 Nc6", "Nimzowitsch Defense"),
    ("e4 b6", "Owen Defense"),
    ("e4 g5", "Borg Defense"),
    ("e4 a6", "St. George Defense"),
    // ---------------------------------------------------------------- 1.d4
    ("d4", "Queen's Pawn Game"),
    ("d4 d5", "Queen's Pawn Game"),
    ("d4 d5 Nf3", "Queen's Pawn Game: Zukertort Variation"),
    ("d4 d5 Bf4", "London System"),
    ("d4 d5 Nf3 Nf6 Bf4", "London System"),
    ("d4 Nf6 Bf4", "London System"),
    ("d4 Nf6 Nf3 d5 Bf4", "London System"),
    ("d4 d5 Nc3 Nf6 Bf4", "London System: Jobava London"),
    ("d4 Nf6 Nc3 d5 Bf4", "London System: Jobava London"),
    ("d4 d5 Nc3 Nf6 Bg5", "Queen's Pawn Game: Veresov Attack"),
    ("d4 d5 Nf3 Nf6 e3", "Colle System"),
    ("d4 d5 Nf3 Nf6 Bg5", "Queen's Pawn Game: Torre Attack"),
    ("d4 Nf6 Nf3 e6 Bg5", "Queen's Pawn Game: Torre Attack"),
    ("d4 Nf6 Bg5", "Trompowsky Attack"),
    ("d4 Nf6 Bg5 Ne4", "Trompowsky Attack: Classical Defense"),
    ("d4 d5 e4", "Blackmar-Diemer Gambit"),
    ("d4 d5 e4 dxe4", "Blackmar-Diemer Gambit Accepted"),
    (
        "d4 d5 e4 dxe4 Nc3 Nf6 f3",
        "Blackmar-Diemer Gambit: Main Line",
    ),
    // Queen's Gambit
    ("d4 d5 c4", "Queen's Gambit"),
    ("d4 d5 c4 e6", "Queen's Gambit Declined"),
    (
        "d4 d5 c4 e6 cxd5 exd5",
        "Queen's Gambit Declined: Exchange Variation",
    ),
    (
        "d4 d5 c4 e6 Nc3 c5",
        "Queen's Gambit Declined: Tarrasch Defense",
    ),
    ("d4 d5 c4 e6 Nc3 Nf6", "Queen's Gambit Declined"),
    (
        "d4 d5 c4 e6 Nc3 Nf6 Bg5",
        "Queen's Gambit Declined: Traditional Variation",
    ),
    (
        "d4 d5 c4 e6 Nc3 Nf6 Bg5 Be7",
        "Queen's Gambit Declined: Traditional Variation",
    ),
    ("d4 d5 c4 Nf6", "Queen's Gambit Declined: Marshall Defense"),
    ("d4 d5 c4 Nc6", "Queen's Gambit Declined: Chigorin Defense"),
    ("d4 d5 c4 e5", "Albin Countergambit"),
    ("d4 d5 c4 dxc4", "Queen's Gambit Accepted"),
    (
        "d4 d5 c4 dxc4 Nf3",
        "Queen's Gambit Accepted: Old Variation",
    ),
    (
        "d4 d5 c4 dxc4 e4",
        "Queen's Gambit Accepted: Central Variation",
    ),
    ("d4 d5 c4 c6", "Slav Defense"),
    ("d4 d5 c4 c6 cxd5 cxd5", "Slav Defense: Exchange Variation"),
    ("d4 d5 c4 c6 Nf3 Nf6", "Slav Defense"),
    ("d4 d5 c4 c6 Nf3 Nf6 Nc3 e6", "Semi-Slav Defense"),
    (
        "d4 d5 c4 c6 Nf3 Nf6 Nc3 e6 e3 Nbd7 Bd3 dxc4 Bxc4 b5",
        "Semi-Slav Defense: Meran Variation",
    ),
    (
        "d4 d5 c4 c6 Nf3 Nf6 Nc3 e6 Bg5 h6",
        "Semi-Slav Defense: Moscow Variation",
    ),
    (
        "d4 d5 c4 c6 Nf3 Nf6 Nc3 e6 Bg5 dxc4",
        "Semi-Slav Defense: Botvinnik Variation",
    ),
    // Catalan
    ("d4 Nf6 c4 e6 g3", "Catalan Opening"),
    (
        "d4 Nf6 c4 e6 g3 d5 Bg2 dxc4",
        "Catalan Opening: Open Defense",
    ),
    ("d4 d5 c4 e6 Nf3 Nf6 g3", "Catalan Opening"),
    // Indian systems
    ("d4 Nf6", "Indian Defense"),
    ("d4 Nf6 c4", "Indian Defense"),
    ("d4 Nf6 c4 e5", "Indian Defense: Budapest Defense"),
    (
        "d4 Nf6 c4 e5 dxe5 Ng4",
        "Indian Defense: Budapest Defense, Adler Variation",
    ),
    ("d4 Nf6 c4 c5 d5 b5", "Benoni Defense: Benko Gambit"),
    ("d4 Nf6 c4 c5 d5 e6", "Benoni Defense"),
    ("d4 Nf6 c4 c5 d5 e5", "Benoni Defense: Czech Benoni"),
    (
        "d4 Nf6 c4 c5 d5 e6 Nc3 exd5 cxd5 d6 e4 g6",
        "Benoni Defense: Modern Variation",
    ),
    ("d4 c5 d5", "Benoni Defense: Old Benoni"),
    // Nimzo / Queen's / Bogo
    ("d4 Nf6 c4 e6", "Indian Defense"),
    ("d4 Nf6 c4 e6 Nc3 Bb4", "Nimzo-Indian Defense"),
    (
        "d4 Nf6 c4 e6 Nc3 Bb4 Qc2",
        "Nimzo-Indian Defense: Classical Variation",
    ),
    (
        "d4 Nf6 c4 e6 Nc3 Bb4 Nf3",
        "Nimzo-Indian Defense: Three Knights Variation",
    ),
    (
        "d4 Nf6 c4 e6 Nc3 Bb4 Bg5",
        "Nimzo-Indian Defense: Leningrad Variation",
    ),
    (
        "d4 Nf6 c4 e6 Nc3 Bb4 a3 Bxc3 bxc3",
        "Nimzo-Indian Defense: Sämisch Variation",
    ),
    (
        "d4 Nf6 c4 e6 Nc3 Bb4 Qb3",
        "Nimzo-Indian Defense: Spielmann Variation",
    ),
    ("d4 Nf6 c4 e6 Nf3", "Indian Defense"),
    ("d4 Nf6 c4 e6 Nf3 b6", "Queen's Indian Defense"),
    (
        "d4 Nf6 c4 e6 Nf3 b6 g3",
        "Queen's Indian Defense: Fianchetto Variation",
    ),
    (
        "d4 Nf6 c4 e6 Nf3 b6 a3",
        "Queen's Indian Defense: Petrosian Variation",
    ),
    ("d4 Nf6 c4 e6 Nf3 Bb4+", "Bogo-Indian Defense"),
    // King's Indian / Grünfeld
    ("d4 Nf6 c4 g6", "King's Indian Defense"),
    (
        "d4 Nf6 c4 g6 Nf3 Bg7 g3",
        "King's Indian Defense: Fianchetto Variation",
    ),
    (
        "d4 Nf6 c4 g6 Nc3 Bg7 e4 d6 f3",
        "King's Indian Defense: Sämisch Variation",
    ),
    (
        "d4 Nf6 c4 g6 Nc3 Bg7 e4 d6 f4",
        "King's Indian Defense: Four Pawns Attack",
    ),
    (
        "d4 Nf6 c4 g6 Nc3 Bg7 e4 d6 Be2 O-O Bg5",
        "King's Indian Defense: Averbakh Variation",
    ),
    (
        "d4 Nf6 c4 g6 Nc3 Bg7 e4 d6 Nf3 O-O Be2",
        "King's Indian Defense: Classical Variation",
    ),
    ("d4 Nf6 c4 g6 Nc3 d5", "Grünfeld Defense"),
    (
        "d4 Nf6 c4 g6 Nc3 d5 cxd5 Nxd5 e4 Nxc3 bxc3",
        "Grünfeld Defense: Exchange Variation",
    ),
    (
        "d4 Nf6 c4 g6 Nc3 d5 Nf3 Bg7 Qb3",
        "Grünfeld Defense: Russian Variation",
    ),
    // Dutch
    ("d4 f5", "Dutch Defense"),
    ("d4 f5 e4", "Dutch Defense: Staunton Gambit"),
    ("d4 f5 g3 Nf6 Bg2 g6", "Dutch Defense: Leningrad Variation"),
    (
        "d4 f5 c4 Nf6 g3 e6 Bg2 d5",
        "Dutch Defense: Stonewall Variation",
    ),
    (
        "d4 f5 g3 Nf6 Bg2 e6 Nf3 Be7 O-O O-O c4 d6",
        "Dutch Defense: Classical Variation",
    ),
    // ---------------------------------------------------------------- Flank
    ("c4", "English Opening"),
    ("c4 e5", "English Opening: King's English Variation"),
    (
        "c4 e5 Nc3 Nc6",
        "English Opening: King's English Variation, Reversed Sicilian",
    ),
    (
        "c4 e5 Nc3 Nf6",
        "English Opening: King's English Variation, Four Knights Variation",
    ),
    (
        "c4 e5 Nc3 Nc6 g3 g6 Bg2 Bg7 e4",
        "English Opening: King's English Variation, Botvinnik System",
    ),
    ("c4 c5", "English Opening: Symmetrical Variation"),
    ("c4 Nf6", "English Opening: Anglo-Indian Defense"),
    ("c4 e6", "English Opening: Agincourt Defense"),
    ("c4 c6", "English Opening: Caro-Kann Defensive System"),
    ("c4 f5", "English Opening: Anglo-Dutch Defense"),
    ("Nf3", "Zukertort Opening"),
    ("Nf3 d5", "Zukertort Opening"),
    ("Nf3 d5 c4", "Réti Opening"),
    ("Nf3 d5 e4", "Zukertort Opening: Tennison Gambit"),
    ("Nf3 d5 g3", "Zukertort Opening: Kingside Fianchetto"),
    ("Nf3 d5 g3 Nf6 Bg2", "King's Indian Attack"),
    ("f4", "Bird Opening"),
    ("f4 d5", "Bird Opening: Dutch Variation"),
    ("f4 e5", "Bird Opening: From Gambit"),
    ("b3", "Nimzo-Larsen Attack"),
    ("b3 Nf6", "Nimzo-Larsen Attack: Modern Variation"),
    ("g4", "Grob Opening"),
    ("b4", "Polish Opening"),
    ("Nc3", "Van Geet Opening"),
    ("d3", "Mieses Opening"),
    ("g3", "Hungarian Opening"),
    ("e3", "Van't Kruijs Opening"),
    ("a3", "Anderssen's Opening"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use shakmaty::{san::San, Chess, Position};
    use std::collections::HashSet;
    use std::str::FromStr;

    #[test]
    fn every_entry_is_legal_san() {
        for &(line, name) in TABLE {
            let mut pos = Chess::default();
            for mv in line.split_ascii_whitespace() {
                let san = San::from_str(mv).unwrap_or_else(|e| panic!("{name}: bad SAN {mv}: {e}"));
                let m = san
                    .to_move(&pos)
                    .unwrap_or_else(|e| panic!("{name} ({line}): illegal {mv}: {e}"));
                pos.play_unchecked(&m);
            }
        }
    }

    #[test]
    fn no_duplicates_or_empty_names() {
        let mut seen = HashSet::new();
        for &(line, name) in TABLE {
            assert!(!name.trim().is_empty(), "empty name for {line}");
            assert!(!line.trim().is_empty(), "empty line for {name}");
            let key: Vec<&str> = line.split_ascii_whitespace().map(norm).collect();
            assert!(seen.insert(key), "duplicate sequence: {line}");
        }
    }

    #[test]
    fn longest_prefix_wins() {
        let sans = ["e4", "e5", "Nf3", "Nc6", "Bb5", "a6"];
        assert_eq!(opening_name(&sans), Some(("Ruy Lopez: Morphy Defense", 6)));
        // Extra moves beyond the table still match the longest known prefix.
        let longer = [
            "e4", "e5", "Nf3", "Nc6", "Bb5", "a6", "Ba4", "Nf6", "O-O", "Nxe4", "d4",
        ];
        assert_eq!(
            opening_name(&longer),
            Some(("Ruy Lopez: Open Variation", 10))
        );
        let plain = ["e4", "e5", "Nf3", "Nc6", "Bb5", "Nf6"];
        assert_eq!(opening_name(&plain), Some(("Ruy Lopez: Berlin Defense", 6)));
        assert_eq!(opening_name(&["e4"]), Some(("King's Pawn Game", 1)));
    }

    #[test]
    fn no_match_returns_none() {
        assert_eq!(opening_name(&[]), None);
        assert_eq!(opening_name(&["h4"]), None);
        assert_eq!(opening_name(&["Na3"]), None);
    }

    #[test]
    fn check_suffix_is_normalized() {
        let a = ["e4", "c5", "Nf3", "d6", "Bb5+"];
        let b = ["e4", "c5", "Nf3", "d6", "Bb5"];
        assert_eq!(
            opening_name(&a),
            Some(("Sicilian Defense: Moscow Variation", 5))
        );
        assert_eq!(opening_name(&a), opening_name(&b));
        // Table entry has `+`; input without it still matches (and vice versa).
        let c = ["d4", "Nf6", "c4", "e6", "Nf3", "Bb4"];
        assert_eq!(opening_name(&c), Some(("Bogo-Indian Defense", 6)));
    }
}
