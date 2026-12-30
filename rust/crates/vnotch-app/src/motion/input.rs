use super::Frame;
use crate::timer::Control;
use vnotch_core::platform::NotchView;

pub(super) enum PagePress {
    OpenTimer,
    Timer(Control),
    Drag,
    Background,
    Consumed,
}

pub(super) fn page_press(
    target: NotchView,
    frame: &Frame,
    (x, y): (f64, f64),
    (opens_timer, allow_drag): (impl FnOnce() -> bool, bool),
) -> PagePress {
    match target {
        NotchView::Media if frame.right_column((x, y)) => {
            if opens_timer() {
                PagePress::OpenTimer
            } else {
                PagePress::Consumed
            }
        }
        NotchView::Timer if (34.0..362.0).contains(&y) && (20.0..580.0).contains(&x) => {
            PagePress::Timer(Control::at(x, y))
        }
        _ if allow_drag => PagePress::Drag,
        _ => PagePress::Background,
    }
}
