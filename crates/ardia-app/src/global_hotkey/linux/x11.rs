use std::sync::{Arc, Mutex, PoisonError, Weak};

use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{ConnectionExt as _, GrabMode, Keycode, ModMask, Window};
use x11rb::rust_connection::RustConnection;

use super::{hop, pressed};
use crate::coordinator::AppCoordinator;
use crate::global_hotkey::registry::{GlobalShortcut, Presses};
use crate::global_hotkey::search::HotKeyRole;
use crate::global_hotkey::{self, Chord};

const SHIFT: u16 = 1;
const LOCK: u16 = 2;
const CONTROL: u16 = 4;
const ALT: u16 = 8;
const NUM_LOCK: u16 = 16;
const SUPER: u16 = 64;
const LOCK_STATES: [u16; 4] = [0, LOCK, NUM_LOCK, LOCK | NUM_LOCK];
const CHORD_MASK: u16 = SHIFT | CONTROL | ALT | SUPER;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Grab {
    ticket: u64,
    role: HotKeyRole,
    keycode: Keycode,
    mods: u16,
}

pub struct X11 {
    connection: Arc<RustConnection>,
    root: Window,
    grabs: Arc<Mutex<Vec<Grab>>>,
    next: u64,
}

pub fn x_modifiers(modifiers: u32) -> u16 {
    let has = |bit: u32| modifiers & bit != 0;
    (if has(global_hotkey::MOD_COMMAND) {
        CONTROL
    } else {
        0
    }) | if has(global_hotkey::MOD_OPTION) {
        ALT
    } else {
        0
    } | if has(global_hotkey::MOD_CONTROL) {
        SUPER
    } else {
        0
    } | if has(global_hotkey::MOD_SHIFT) {
        SHIFT
    } else {
        0
    }
}

fn grabbed(grabs: &Mutex<Vec<Grab>>, keycode: Keycode, state: u16) -> Option<Grab> {
    let mods = state & CHORD_MASK;
    grabs
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|grab| grab.keycode == keycode && grab.mods == mods)
        .copied()
}

impl X11 {
    pub fn start(coordinator: Weak<AppCoordinator>) -> Option<Self> {
        let (connection, screen) = match x11rb::connect(None) {
            Ok(connected) => connected,
            Err(problem) => {
                log::info!("the X server didn't take a global shortcut connection: {problem}");
                return None;
            }
        };
        let root = connection.setup().roots.get(screen)?.root;
        let connection = Arc::new(connection);
        let grabs = Arc::new(Mutex::new(Vec::new()));
        let listening = (Arc::clone(&connection), Arc::clone(&grabs));
        let started = crate::counted::thread_under(
            "ardia-global-shortcuts",
            crate::counted::token(),
            move || listen(&listening.0, &listening.1, &coordinator),
        );
        if let Err(problem) = started {
            log::warn!("the global shortcut thread didn't start: {problem}");
            return None;
        }
        Some(X11 {
            connection,
            root,
            grabs,
            next: 0,
        })
    }

    fn keycode(&self, keysym: u32) -> Option<Keycode> {
        let setup = self.connection.setup();
        let first = setup.min_keycode;
        let count = setup.max_keycode.checked_sub(first)?.checked_add(1)?;
        let mapping = self
            .connection
            .get_keyboard_mapping(first, count)
            .ok()?
            .reply()
            .ok()?;
        let per = usize::from(mapping.keysyms_per_keycode).max(1);
        let index = mapping
            .keysyms
            .chunks(per)
            .position(|syms| syms.iter().take(2).any(|sym| *sym == keysym))?;
        first.checked_add(u8::try_from(index).ok()?)
    }

    fn ungrab(&self, keycode: Keycode, mods: u16, locks: &[u16]) {
        for lock in locks {
            if let Err(problem) =
                self.connection
                    .ungrab_key(keycode, self.root, ModMask::from(mods | lock))
            {
                log::debug!("the X server didn't release a global shortcut: {problem}");
            }
        }
        if let Err(problem) = self.connection.flush() {
            log::debug!("the X connection didn't flush: {problem}");
        }
    }
}

impl GlobalShortcut for X11 {
    type Handle = u64;

    fn register(&mut self, role: HotKeyRole, chord: Chord) -> Option<u64> {
        let keycode = self.keycode(chord.key_code)?;
        let mods = x_modifiers(chord.modifiers);
        for (done, lock) in LOCK_STATES.iter().enumerate() {
            let grabbed = self
                .connection
                .grab_key(
                    false,
                    self.root,
                    ModMask::from(mods | lock),
                    keycode,
                    GrabMode::ASYNC,
                    GrabMode::ASYNC,
                )
                .ok()
                .and_then(|cookie| cookie.check().ok())
                .is_some();
            if !grabbed {
                self.ungrab(keycode, mods, &LOCK_STATES[..done]);
                return None;
            }
        }
        self.next += 1;
        let ticket = self.next;
        self.grabs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Grab {
                ticket,
                role,
                keycode,
                mods,
            });
        Some(ticket)
    }

    fn unregister(&mut self, _: HotKeyRole, ticket: u64) {
        let released = {
            let mut grabs = self.grabs.lock().unwrap_or_else(PoisonError::into_inner);
            let at = grabs.iter().position(|grab| grab.ticket == ticket);
            at.map(|at| grabs.remove(at))
        };
        if let Some(grab) = released {
            self.ungrab(grab.keycode, grab.mods, &LOCK_STATES);
        }
    }
}

fn listen(
    connection: &RustConnection,
    grabs: &Mutex<Vec<Grab>>,
    coordinator: &Weak<AppCoordinator>,
) {
    let mut presses = Presses::default();
    let mut tickets = [0u64; 2];
    while coordinator.strong_count() > 0 {
        let event = match connection.wait_for_event() {
            Ok(event) => event,
            Err(problem) => {
                log::info!("the global shortcut connection to the X server closed: {problem}");
                return;
            }
        };
        match event {
            Event::KeyPress(key) => {
                let Some(grab) = grabbed(grabs, key.detail, u16::from(key.state)) else {
                    continue;
                };
                if std::mem::replace(&mut tickets[grab.role.index()], grab.ticket) != grab.ticket {
                    presses.forget(grab.role);
                }
                if presses.pressed(grab.role, u64::from(key.time)) {
                    let (role, ticket) = (grab.role, grab.ticket);
                    hop(coordinator, move |app| pressed(app, role, ticket));
                }
            }
            Event::KeyRelease(key) => {
                if let Some(grab) = grabbed(grabs, key.detail, u16::from(key.state)) {
                    presses.released(grab.role, u64::from(key.time));
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ALT, CONTROL, Grab, LOCK, NUM_LOCK, SHIFT, SUPER, grabbed, x_modifiers};
    use crate::global_hotkey::search::HotKeyRole;
    use crate::global_hotkey::{MOD_COMMAND, MOD_CONTROL, MOD_OPTION, MOD_SHIFT};
    use std::sync::Mutex;

    #[test]
    fn chord_modifiers_map_to_the_x_masks() {
        assert_eq!(x_modifiers(MOD_COMMAND | MOD_OPTION), CONTROL | ALT);
        assert_eq!(x_modifiers(MOD_CONTROL | MOD_SHIFT), SUPER | SHIFT);
        assert_eq!(x_modifiers(0), 0);
    }

    #[test]
    fn caps_lock_and_num_lock_still_match_the_grab() {
        let grab = Grab {
            ticket: 3,
            role: HotKeyRole::Little,
            keycode: 57,
            mods: CONTROL | ALT,
        };
        let grabs = Mutex::new(vec![grab]);
        assert_eq!(grabbed(&grabs, 57, CONTROL | ALT), Some(grab));
        assert_eq!(
            grabbed(&grabs, 57, CONTROL | ALT | LOCK | NUM_LOCK),
            Some(grab)
        );
        assert_eq!(grabbed(&grabs, 57, CONTROL), None);
        assert_eq!(grabbed(&grabs, 58, CONTROL | ALT), None);
    }
}
