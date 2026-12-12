//! Undo/redo: inverse edits + cursor, coalesced per word and within 1 s (injected clock); paste,
//! cut, newline are own groups; cap 1000 groups / 8 MiB; redo cleared on edit. Owner: E1.2.
