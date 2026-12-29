//! Where the terminals window opens over the dashboard, and where the
//! dashboard comes back to. Only numbers, no window.
//!
//! A [`Frame`] counts in the unit in which the system places windows: pixels on
//! Windows, points on a Mac, where every display has pixels of its own. What
//! goes to a page is a [`Part`], in CSS pixels of its window.

use serde::Serialize;

/// The dashboard's size when it has none yet, in CSS pixels.
pub(crate) const DASHBOARD_SIZE: (f64, f64) = (1000.0, 740.0);
/// The size of the terminals window until the person changes it.
pub(crate) const TERMINALS_SIZE: (f64, f64) = (1280.0, 800.0);
/// What a new window leaves free of a display that is too low for it: room for
/// its title bar and a little air, in CSS pixels.
const TITLE_BAR: f64 = 48.0;
/// What stays of a frame that lies beside the window it should be a part of.
const LEAST: f64 = 40.0;

/// A place on the desktop with an area.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Frame {
    x: Span,
    y: Span,
}

/// One direction of a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Span {
    start: f64,
    size: f64,
}

/// A display without its menu bar, Dock or taskbar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Display {
    pub work: Frame,
    /// How many of the desktop's units make one CSS pixel.
    pub scale: f64,
}

/// A part of a window, for its page.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub(crate) struct Part {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

/// Where both windows were when the terminals took the dashboard's place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Start {
    pub dashboard: Frame,
    pub terminals: Frame,
}

impl Span {
    fn end(self) -> f64 {
        self.start + self.size
    }

    /// The same size, moved as little as it takes to lie inside `other`. What
    /// is larger than `other` covers it.
    fn inside(self, other: Span) -> Self {
        let (a, b) = (other.start, other.end() - self.size);
        Self {
            start: self.start.clamp(a.min(b), a.max(b)),
            ..self
        }
    }

    fn overlap(self, other: Span) -> f64 {
        self.end().min(other.end()) - self.start.max(other.start)
    }

    /// `size` around the middle of this one.
    fn around(self, size: f64) -> Self {
        Self {
            start: (self.start + (self.size - size) / 2.0).round(),
            size,
        }
    }

    /// How far a window went from here to `now`. If only one of its edges
    /// moved, or both apart, it was made larger or smaller and stayed.
    fn moved(self, now: Span) -> f64 {
        let (first, last) = (now.start - self.start, now.end() - self.end());
        if first * last <= 0.0 {
            0.0
        } else {
            first.abs().min(last.abs()) * first.signum()
        }
    }

    /// The part of `other` in here, as start and size from this start.
    fn part(self, other: Span) -> Self {
        let least = LEAST.min(self.size);
        let start = other.start.clamp(self.start, self.end() - least);
        let end = other.end().clamp(start + least, self.end());
        Self {
            start: start - self.start,
            size: end - start,
        }
    }
}

impl Frame {
    /// `None` for a window without an area, as Windows describes a minimized
    /// one.
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> Option<Self> {
        let usable = [x, y, width, height].iter().all(|n| n.is_finite());
        (usable && width > 0.0 && height > 0.0).then_some(Self {
            x: Span {
                start: x,
                size: width,
            },
            y: Span {
                start: y,
                size: height,
            },
        })
    }

    pub fn origin(&self) -> (f64, f64) {
        (self.x.start, self.y.start)
    }

    pub fn size(&self) -> (f64, f64) {
        (self.x.size, self.y.size)
    }

    pub fn css_size(&self, scale: f64) -> (f64, f64) {
        (self.x.size / scale, self.y.size / scale)
    }

    /// What `other` covers of this window, for its page.
    pub fn part(&self, other: &Frame, scale: f64) -> Part {
        let (x, y) = (self.x.part(other.x), self.y.part(other.y));
        Part {
            left: x.start / scale,
            top: y.start / scale,
            width: x.size / scale,
            height: y.size / scale,
        }
    }
}

/// A size in CSS pixels as this display counts it, and never larger than it.
fn on(display: &Display, css: (f64, f64)) -> (f64, f64) {
    let fit = |css: f64, room: Span| (css * display.scale).round().min(room.size);
    (fit(css.0, display.work.x), fit(css.1, display.work.y))
}

/// The size of a new window in CSS pixels: the one its page wants, or less on a
/// display that is too small for it.
pub(crate) fn first_size(display: &Display, wanted: (f64, f64)) -> (f64, f64) {
    let (width, height) = display.work.css_size(display.scale);
    (wanted.0.min(width), wanted.1.min(height - TITLE_BAR))
}

/// The display that shows most of `frame`, or else the nearest one.
pub(crate) fn display_of<'a>(frame: &Frame, displays: &'a [Display]) -> Option<&'a Display> {
    let shown = |display: &Display| {
        let (x, y) = (
            frame.x.overlap(display.work.x),
            frame.y.overlap(display.work.y),
        );
        // Without a common area these are the distances, below zero.
        if x > 0.0 && y > 0.0 {
            x * y
        } else {
            x.min(0.0) + y.min(0.0)
        }
    };
    displays.iter().max_by(|a, b| shown(a).total_cmp(&shown(b)))
}

/// Where a dashboard would stand if there were one.
pub(crate) fn middle(display: &Display) -> Frame {
    let (width, height) = on(display, DASHBOARD_SIZE);
    Frame {
        x: display.work.x.around(width),
        y: display.work.y.around(height),
    }
}

/// The frame of the terminals window when it takes the place of `dashboard`:
/// around its middle, never smaller than it, and all of it on the display.
/// `wanted` is in CSS pixels.
pub(crate) fn opened(dashboard: Frame, wanted: (f64, f64), display: &Display) -> Frame {
    let (width, height) = on(display, wanted);
    let open = |from: Span, wanted: f64, room: Span| {
        let size = wanted.max(from.size.round()).min(room.size);
        from.around(size).inside(room)
    };
    Frame {
        x: open(dashboard.x, width, display.work.x),
        y: open(dashboard.y, height, display.work.y),
    }
}

/// Where the dashboard comes back to: where it was, plus how far the terminals
/// window was moved since. If one of the two fits into the other, it does so
/// there too. The display always holds all of the dashboard. `size` is in CSS
/// pixels.
pub(crate) fn came_back(
    size: (f64, f64),
    start: Option<&Start>,
    terminals: Frame,
    display: &Display,
) -> Frame {
    let (width, height) = on(display, size);
    let back = |size: f64, was: Option<(Span, Span)>, now: Span, room: Span| {
        let place = match was {
            Some((dashboard, terminals)) => Span {
                start: (dashboard.start + terminals.moved(now)).round(),
                size,
            },
            None => now.around(size),
        };
        place.inside(now).inside(room)
    };
    Frame {
        x: back(
            width,
            start.map(|s| (s.dashboard.x, s.terminals.x)),
            terminals.x,
            display.work.x,
        ),
        y: back(
            height,
            start.map(|s| (s.dashboard.y, s.terminals.y)),
            terminals.y,
            display.work.y,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(x: f64, y: f64, width: f64, height: f64) -> Frame {
        Frame::new(x, y, width, height).unwrap()
    }

    fn display(x: f64, y: f64, width: f64, height: f64, scale: f64) -> Display {
        Display {
            work: frame(x, y, width, height),
            scale,
        }
    }

    /// A 14-inch MacBook, in points: a menu bar above, a Dock below.
    fn laptop() -> Display {
        display(0.0, 33.0, 1512.0, 870.0, 1.0)
    }

    fn part(left: f64, top: f64, width: f64, height: f64) -> Part {
        Part {
            left,
            top,
            width,
            height,
        }
    }

    fn inside(outer: &Frame, inner: &Frame) -> bool {
        let fits = |outer: Span, inner: Span| {
            inner.start >= outer.start - 0.01 && inner.end() <= outer.end() + 0.01
        };
        fits(outer.x, inner.x) && fits(outer.y, inner.y)
    }

    #[test]
    fn a_minimized_window_has_no_frame() {
        // What Windows answers for one.
        assert_eq!(Frame::new(-32000.0, -32000.0, 0.0, 0.0), None);
        assert_eq!(Frame::new(0.0, 0.0, 1000.0, 0.0), None);
        assert_eq!(Frame::new(0.0, 0.0, -1.0, 740.0), None);
        assert_eq!(Frame::new(f64::NAN, 0.0, 1000.0, 740.0), None);
        assert_eq!(Frame::new(0.0, 0.0, f64::INFINITY, 740.0), None);
    }

    #[test]
    fn the_terminals_open_around_the_middle_of_the_dashboard() {
        let dashboard = frame(256.0, 100.0, 1000.0, 740.0);
        let terminals = opened(dashboard, TERMINALS_SIZE, &laptop());
        assert_eq!(terminals, frame(116.0, 70.0, 1280.0, 800.0));
        assert_eq!(
            terminals.part(&dashboard, 1.0),
            part(140.0, 30.0, 1000.0, 740.0)
        );
    }

    #[test]
    fn the_terminals_stay_on_the_display_and_are_never_smaller_than_the_dashboard() {
        // Close to the right edge.
        let dashboard = frame(500.0, 150.0, 1000.0, 740.0);
        let terminals = opened(dashboard, TERMINALS_SIZE, &laptop());
        assert_eq!(terminals, frame(232.0, 103.0, 1280.0, 800.0));
        assert_eq!(
            terminals.part(&dashboard, 1.0),
            part(268.0, 47.0, 1000.0, 740.0)
        );
        // Larger than the terminals would be.
        let wide = frame(10.0, 40.0, 1400.0, 700.0);
        assert_eq!(
            opened(wide, TERMINALS_SIZE, &laptop()),
            frame(10.0, 33.0, 1400.0, 800.0)
        );
        // The person had made the terminals small.
        assert_eq!(
            opened(dashboard, (600.0, 420.0), &laptop()),
            frame(500.0, 150.0, 1000.0, 740.0)
        );
    }

    #[test]
    fn a_dashboard_over_the_whole_display_gives_its_whole_place() {
        let whole = laptop().work;
        let terminals = opened(whole, TERMINALS_SIZE, &laptop());
        assert_eq!(terminals, whole);
        assert_eq!(terminals.part(&whole, 1.0), part(0.0, 0.0, 1512.0, 870.0));
        // Windows lets a maximized window stand out on every side.
        let pc = display(0.0, 0.0, 1920.0, 1032.0, 1.0);
        let over = frame(-8.0, -8.0, 1936.0, 1048.0);
        let terminals = opened(over, TERMINALS_SIZE, &pc);
        assert_eq!(terminals, pc.work);
        assert_eq!(terminals.part(&over, 1.0), part(0.0, 0.0, 1920.0, 1032.0));
    }

    #[test]
    fn half_of_the_dashboard_off_the_screen_is_half_a_dashboard_for_the_page() {
        let dashboard = frame(-500.0, 300.0, 1000.0, 740.0);
        let terminals = opened(dashboard, TERMINALS_SIZE, &laptop());
        assert_eq!(terminals, frame(0.0, 103.0, 1280.0, 800.0));
        assert_eq!(
            terminals.part(&dashboard, 1.0),
            part(0.0, 197.0, 500.0, 603.0)
        );
    }

    #[test]
    fn a_display_smaller_than_the_window_is_filled() {
        let small = display(0.0, 25.0, 1152.0, 640.0, 1.0);
        let dashboard = frame(76.0, 0.0, 1000.0, 740.0);
        let terminals = opened(dashboard, TERMINALS_SIZE, &small);
        assert_eq!(terminals, small.work);
        assert_eq!(
            terminals.part(&dashboard, 1.0),
            part(76.0, 0.0, 1000.0, 640.0)
        );
    }

    #[test]
    fn the_page_hears_css_pixels_at_every_scale() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let px = |css: f64| css * scale;
            // To the left of the first display and above it.
            let work = display(px(-1920.0), px(-200.0), px(1920.0), px(1040.0), scale);
            let dashboard = frame(px(-1500.0), px(-100.0), px(1000.0), px(740.0));
            let terminals = opened(dashboard, TERMINALS_SIZE, &work);
            assert!(inside(&work.work, &terminals), "{scale}");
            assert_eq!(
                terminals,
                frame(px(-1640.0), px(-130.0).round(), px(1280.0), px(800.0)),
                "{scale}"
            );
            let shown = terminals.part(&dashboard, scale);
            assert_eq!((shown.left, shown.width), (140.0, 1000.0), "{scale}");
            assert!((shown.top - 30.0).abs() < 1.0, "{scale}: {shown:?}");
        }
    }

    #[test]
    fn windows_stand_on_whole_pixels() {
        let work = display(0.0, 0.0, 2560.0, 1400.0, 1.25);
        let at = opened(frame(333.0, 77.0, 1251.0, 925.0), (1281.0, 801.0), &work);
        for edge in [at.x.start, at.y.start, at.x.size, at.y.size] {
            assert_eq!(edge.fract(), 0.0, "{at:?}");
        }
    }

    #[test]
    fn a_window_belongs_to_the_display_that_shows_most_of_it() {
        let left = display(-1920.0, 0.0, 1920.0, 1040.0, 1.0);
        let all = [laptop(), left];
        let on = |x: f64, y: f64| display_of(&frame(x, y, 1000.0, 740.0), &all).copied();
        assert_eq!(on(100.0, 100.0), Some(laptop()));
        assert_eq!(on(-600.0, 100.0), Some(left));
        assert_eq!(on(-400.0, 100.0), Some(laptop()));
        // On none of them, such as a display that is not connected any more.
        assert_eq!(on(-9000.0, 100.0), Some(left));
        assert_eq!(on(9000.0, 9000.0), Some(laptop()));
        assert_eq!(display_of(&frame(0.0, 0.0, 10.0, 10.0), &[]), None);
    }

    #[test]
    fn without_a_dashboard_its_place_is_the_middle_of_the_display() {
        assert_eq!(middle(&laptop()), frame(256.0, 98.0, 1000.0, 740.0));
        let pc = display(0.0, 0.0, 2560.0, 1560.0, 2.0);
        assert_eq!(middle(&pc), frame(280.0, 40.0, 2000.0, 1480.0));
        let small = display(0.0, 0.0, 900.0, 600.0, 1.0);
        assert_eq!(middle(&small), small.work);
    }

    #[test]
    fn a_new_window_is_never_larger_than_the_display() {
        let setup = (900.0, 720.0);
        assert_eq!(first_size(&laptop(), setup), setup);
        // 1920 by 1080 pixels at 150 %, over a taskbar.
        let pc = display(0.0, 0.0, 1920.0, 1008.0, 1.5);
        assert_eq!(first_size(&pc, setup), (900.0, 624.0));
        assert_eq!(first_size(&pc, DASHBOARD_SIZE), (1000.0, 624.0));
        // 1366 by 768 pixels, and one that is too narrow as well.
        let old = display(0.0, 0.0, 1366.0, 728.0, 1.0);
        assert_eq!(first_size(&old, setup), (900.0, 680.0));
        let small = display(0.0, 0.0, 800.0, 552.0, 1.0);
        assert_eq!(first_size(&small, setup), (800.0, 504.0));
    }

    fn start() -> Start {
        let dashboard = frame(256.0, 98.0, 1000.0, 740.0);
        Start {
            dashboard,
            terminals: opened(dashboard, TERMINALS_SIZE, &laptop()),
        }
    }

    fn back(terminals: Frame, on: &Display) -> Frame {
        came_back(DASHBOARD_SIZE, Some(&start()), terminals, on)
    }

    /// The window of [`start`], moved and with other sizes.
    fn changed(x: f64, y: f64, wider: f64, higher: f64) -> Frame {
        let Frame { x: across, y: down } = start().terminals;
        frame(
            across.start + x,
            down.start + y,
            across.size + wider,
            down.size + higher,
        )
    }

    #[test]
    fn the_dashboard_comes_back_to_where_it_was() {
        let Start {
            dashboard,
            terminals,
        } = start();
        assert_eq!(back(terminals, &laptop()), dashboard);
        assert_eq!(
            terminals.part(&dashboard, 1.0),
            part(140.0, 30.0, 1000.0, 740.0)
        );
    }

    #[test]
    fn a_moved_window_takes_the_dashboard_along() {
        assert_eq!(
            back(changed(90.0, 20.0, 0.0, 0.0), &laptop()),
            frame(346.0, 118.0, 1000.0, 740.0)
        );
        // To a display on the left.
        let left = display(-1920.0, 0.0, 1920.0, 1040.0, 1.0);
        assert_eq!(
            back(changed(-1800.0, 0.0, 0.0, 0.0), &left),
            frame(-1544.0, 98.0, 1000.0, 740.0)
        );
    }

    #[test]
    fn a_window_that_only_grew_or_filled_the_display_does_not_move_the_dashboard() {
        for terminals in [
            changed(0.0, 0.0, 80.0, 0.0),
            changed(-60.0, 0.0, 60.0, 0.0),
            changed(0.0, -20.0, 0.0, 40.0),
            laptop().work,
        ] {
            assert_eq!(back(terminals, &laptop()), start().dashboard);
        }
    }

    #[test]
    fn the_dashboard_comes_back_inside_the_window_and_the_display() {
        let on = laptop();
        for terminals in [
            // Pushed into each corner, and partly off the screen.
            frame(0.0, 33.0, 1280.0, 800.0),
            frame(232.0, 103.0, 1280.0, 800.0),
            frame(900.0, 500.0, 1280.0, 800.0),
            frame(-900.0, 33.0, 1280.0, 800.0),
            // Smaller than the dashboard.
            frame(500.0, 300.0, 460.0, 420.0),
            frame(30.0, 60.0, 1100.0, 420.0),
        ] {
            let dashboard = back(terminals, &on);
            assert!(inside(&on.work, &dashboard), "{terminals:?}");
            assert_eq!(dashboard.css_size(1.0), DASHBOARD_SIZE);
            let shown = terminals.part(&dashboard, on.scale);
            let (width, height) = terminals.css_size(1.0);
            assert!(shown.width >= LEAST && shown.height >= LEAST, "{shown:?}");
            assert!(shown.left >= 0.0 && shown.left + shown.width <= width);
            assert!(shown.top >= 0.0 && shown.top + shown.height <= height);
        }
        // There is room for all of it in a window that is larger.
        let corner = frame(232.0, 103.0, 1280.0, 800.0);
        assert!(inside(&corner, &back(corner, &on)));
    }

    #[test]
    fn the_dashboard_keeps_its_size_on_a_display_with_another_scale() {
        let sharp = display(1920.0, 0.0, 3840.0, 2080.0, 2.0);
        let there = frame(2500.0, 200.0, 2560.0, 1600.0);
        let dashboard = back(there, &sharp);
        assert_eq!(dashboard.css_size(2.0), DASHBOARD_SIZE);
        assert!(inside(&there, &dashboard));
        let small = display(0.0, 0.0, 900.0, 600.0, 1.0);
        assert_eq!(back(small.work, &small), small.work);
    }

    #[test]
    fn a_dashboard_that_was_never_there_comes_to_the_middle_of_the_window() {
        let terminals = frame(100.0, 60.0, 1280.0, 800.0);
        assert_eq!(
            came_back(DASHBOARD_SIZE, None, terminals, &laptop()),
            frame(240.0, 90.0, 1000.0, 740.0)
        );
    }

    #[test]
    fn a_part_beside_the_window_is_a_small_piece_at_the_nearest_edge() {
        let window = frame(0.0, 0.0, 1280.0, 800.0);
        let beside = frame(2000.0, -900.0, 1000.0, 740.0);
        assert_eq!(window.part(&beside, 1.0), part(1240.0, 0.0, 40.0, 40.0));
        assert_eq!(
            frame(0.0, 0.0, 30.0, 20.0).part(&beside, 1.0),
            part(0.0, 0.0, 30.0, 20.0)
        );
    }
}
