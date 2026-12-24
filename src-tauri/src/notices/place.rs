//! Where the notice stands: above the place of the pill, whether the pill is
//! there or not, so that both can be read. In the middle of the display with
//! the app in front. On a display without the pill it is the same place.

use crate::overlay::{above_bottom, PILL_HEIGHT};

/// The window in logical points. It is larger than the card, so the texts about
/// its buttons have room, and only the card takes clicks (`src/notice.css`).
pub(super) const SIZE: (f64, f64) = (480.0, 280.0);
/// From the middle of the pill to the card, as for a question by voice
/// (`.ask` in `src/pill.css`).
const ABOVE_PILL: f64 = 24.0;
/// Room under the card for its shadow (`#notice` in `src/notice.css`).
const BELOW_CARD: f64 = 14.0;

/// A whole display in the units in which the system places windows: points on a
/// Mac, pixels on Windows. `scale` is how many of them make a logical point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Display {
    pub origin: (f64, f64),
    pub size: (f64, f64),
    pub scale: f64,
    /// What the Dock or the taskbar takes at the bottom, in logical points.
    pub reserved: f64,
}

impl Display {
    /// The top left corner of the window here.
    pub(super) fn place(&self) -> (f64, f64) {
        let (width, height) = SIZE;
        let pill = above_bottom(self.reserved) + PILL_HEIGHT / 2.0;
        let bottom = pill + ABOVE_PILL - BELOW_CARD;
        (
            self.origin.0 + (self.size.0 - width * self.scale) / 2.0,
            self.origin.1 + self.size.1 - (bottom + height) * self.scale,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTICE: &str = include_str!("../../../src/notice.css");
    const PILL: &str = include_str!("../../../src/pill.css");

    #[test]
    fn the_card_stands_above_the_pill_on_any_display() {
        let near = Display {
            origin: (0.0, 0.0),
            size: (1512.0, 982.0),
            scale: 1.0,
            reserved: 74.0,
        };
        // The pill's middle is at 982 - 96 - 22 = 864, and the card ends 24
        // above it, 14 over the bottom of its window.
        assert_eq!(near.place(), (516.0, 574.0));
        // On the left, and with two pixels for each point.
        let far = Display {
            origin: (-3840.0, -200.0),
            size: (3840.0, 2160.0),
            scale: 2.0,
            reserved: 0.0,
        };
        assert_eq!(far.place(), (-2400.0, 1144.0));
    }

    #[test]
    fn a_large_dock_covers_neither_the_pill_nor_the_card() {
        // A Dock of the usual size and a taskbar leave the pill where it is.
        assert_eq!((above_bottom(0.0), above_bottom(74.0)), (96.0, 96.0));
        assert_eq!(above_bottom(107.0), 115.0);
        let place = |reserved| {
            Display {
                origin: (0.0, 0.0),
                size: (1710.0, 1107.0),
                scale: 1.0,
                reserved,
            }
            .place()
        };
        assert_eq!(place(107.0).1, place(74.0).1 - 19.0);
    }

    #[test]
    fn the_page_and_the_window_agree() {
        let (width, height) = SIZE;
        assert!(NOTICE.contains(&format!("window of {width} × {height}")));
        assert!(NOTICE.contains(&format!("  bottom: {BELOW_CARD}px;")));
        assert!(PILL.contains(&format!("bottom: calc(50% + {ABOVE_PILL}px);")));
    }
}
