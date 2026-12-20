use ardia_state::shortcuts::ShiftLayer;

use crate::coordinator::AppCoordinator;

pub fn works_from_other_apps() -> bool {
    false
}

pub fn live_shift_layer() -> ShiftLayer {
    ShiftLayer::us()
}

pub(crate) fn app_in_front() -> bool {
    crate::global_hotkey::app_active_noted()
}

pub(crate) fn sync(_: &AppCoordinator) {}
