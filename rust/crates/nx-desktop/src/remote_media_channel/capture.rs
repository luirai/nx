//! Capture worker boundary. Capture requests and encoder health live in the
//! channel state, while this module reserves the capture responsibility for
//! future platform backends without adding another session state machine.
