//! The terminals window takes the place of the dashboard and gives it back, so
//! that both feel like one window. [`Stage`] knows how far this is and says
//! what comes next. It touches no window: `stage.rs` takes the steps.

use std::time::Duration;

/// How long a page may take for its part of a movement. Then it goes on
/// without the page, so that nobody is left without a window.
const PATIENCE: Duration = Duration::from_secs(3);
/// How long the terminals stay behind the dashboard, which draws itself.
const COVERED: Duration = Duration::from_millis(500);

/// Something to do with a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// Make the terminals window over the dashboard. Its page shows it.
    BuildTerminals,
    /// Open the terminals window like any other.
    OpenTerminals,
    /// Bring it to the front, with the keyboard.
    ShowTerminals,
    /// Its page fills the window now, so the window can have its shadow.
    Shadow,
    CloseTerminals,
    ShowDashboard,
    HideDashboard,
    CloseDashboard,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    /// There is no terminals window.
    #[default]
    Closed,
    /// It was made, and its page opens from the dashboard's place to its full
    /// size once it is `shown`.
    Entering { shown: bool },
    /// It is there, and nothing moves.
    Open,
    /// Its page closes down to the dashboard's place.
    Leaving,
    /// The dashboard is in front again. The window behind it goes as soon as
    /// the dashboard has drawn itself, or is `closing` already.
    Left { closing: bool },
}

/// Asked for while the last window was still closing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Again {
    Open,
    Ask,
}

#[derive(Debug, Default)]
pub(crate) struct Stage {
    phase: Phase,
    /// The terminals are there instead of the dashboard, which is hidden or
    /// will be in a moment.
    instead: bool,
    /// That dashboard holds work that the person has not sent yet.
    unsent: bool,
    /// Counts the movements, so that a timer of an earlier one does nothing.
    turn: u32,
    /// The supernova has been seen since Keebye was started.
    nova_seen: bool,
    again: Option<Again>,
}

impl Stage {
    pub const fn new() -> Self {
        Self {
            phase: Phase::Closed,
            instead: false,
            unsent: false,
            turn: 0,
            nova_seen: false,
            again: None,
        }
    }

    /// Whether the person sees the terminals where the dashboard would be.
    pub fn is_instead(&self) -> bool {
        self.instead && matches!(self.phase, Phase::Entering { .. } | Phase::Open)
    }

    /// Keebye was opened again, from the Dock for example: whether that brings
    /// the terminals and not the dashboard. `dashboard`: there is one.
    pub fn comes_forward(&self, dashboard: bool) -> bool {
        (self.instead || !dashboard) && matches!(self.phase, Phase::Entering { .. } | Phase::Open)
    }

    /// For [`Stage::late`].
    pub fn turn(&self) -> u32 {
        self.turn
    }

    /// How long to wait for the page before [`Stage::late`].
    pub fn patience(&self) -> Option<Duration> {
        match self.phase {
            Phase::Closed | Phase::Open => None,
            Phase::Entering { .. } => Some(PATIENCE),
            // Another page may have to start first.
            Phase::Leaving => Some(PATIENCE * 2),
            Phase::Left { .. } => Some(COVERED),
        }
    }

    /// Whether the way back that began in `turn` still runs.
    pub fn leaves(&self, turn: u32) -> bool {
        self.phase == Phase::Leaving && self.turn == turn
    }

    /// Terminals was pressed. `dashboard`: one is on the screen. While a
    /// movement runs, no other one begins, but that dashboard has put its
    /// content away, so the terminals stand for it from now on.
    pub fn open(&mut self, dashboard: bool) -> Vec<Step> {
        match self.phase {
            Phase::Closed => self.enter(dashboard),
            Phase::Open if dashboard => {
                self.instead = true;
                vec![Step::ShowTerminals, Step::HideDashboard]
            }
            Phase::Open => vec![Step::ShowTerminals],
            Phase::Left { closing } => {
                self.instead = dashboard;
                // A question that waits already brings them too.
                self.again.get_or_insert(Again::Open);
                self.close(closing)
            }
            Phase::Entering { .. } | Phase::Leaving => {
                self.instead |= dashboard;
                vec![]
            }
        }
    }

    /// The question whether to quit needs the terminals window, in any state
    /// and without a movement.
    pub fn ask(&mut self) -> Vec<Step> {
        match self.phase {
            Phase::Closed => {
                self.phase = Phase::Open;
                vec![Step::OpenTerminals]
            }
            Phase::Open => vec![Step::ShowTerminals],
            Phase::Left { closing: true } => {
                self.again = Some(Again::Ask);
                vec![]
            }
            Phase::Entering { .. } | Phase::Leaving | Phase::Left { .. } => {
                let mut steps = vec![Step::ShowTerminals];
                steps.extend(self.stay());
                steps
            }
        }
    }

    fn enter(&mut self, dashboard: bool) -> Vec<Step> {
        self.phase = Phase::Entering { shown: false };
        self.instead = dashboard;
        self.turn = self.turn.wrapping_add(1);
        vec![Step::BuildTerminals]
    }

    /// The window from [`Step::BuildTerminals`] could not be made.
    pub fn failed(&mut self) {
        self.phase = Phase::Closed;
        self.instead = false;
    }

    /// The new page asks how to come in: whether with the supernova, or
    /// `None` to be there at once.
    pub fn entrance(&mut self) -> Option<bool> {
        let waits = self.phase == Phase::Entering { shown: false };
        waits.then(|| {
            // Its time begins now and not when the window was made.
            self.turn = self.turn.wrapping_add(1);
            !std::mem::replace(&mut self.nova_seen, true)
        })
    }

    /// The page has drawn its first state.
    pub fn show(&mut self) -> Vec<Step> {
        if self.phase != (Phase::Entering { shown: false }) {
            return vec![];
        }
        self.phase = Phase::Entering { shown: true };
        self.turn = self.turn.wrapping_add(1);
        vec![Step::ShowTerminals]
    }

    /// The page fills the window.
    pub fn settled(&mut self) -> Vec<Step> {
        if !matches!(self.phase, Phase::Entering { .. }) {
            return vec![];
        }
        let mut steps = self.show();
        steps.extend(self.stay());
        steps
    }

    /// The terminals window stays, open in full.
    pub fn stay(&mut self) -> Vec<Step> {
        self.phase = Phase::Open;
        let mut steps = vec![Step::Shadow];
        if self.instead {
            steps.push(Step::HideDashboard);
        }
        steps
    }

    /// Back to the dashboard. `false`: not now. `dashboard`: one is on the
    /// screen already.
    pub fn leave(&mut self, dashboard: bool) -> bool {
        let can = matches!(self.phase, Phase::Entering { shown: true } | Phase::Open);
        if can {
            self.phase = Phase::Leaving;
            // One that still waits to be hidden stays the one they stand for.
            self.instead |= !dashboard;
            self.turn = self.turn.wrapping_add(1);
        }
        can
    }

    /// The page has closed down to the dashboard's place.
    pub fn left(&mut self) -> Vec<Step> {
        if self.phase != Phase::Leaving {
            return vec![];
        }
        self.phase = Phase::Left { closing: false };
        self.instead = false;
        self.turn = self.turn.wrapping_add(1);
        vec![Step::ShowDashboard]
    }

    /// The dashboard's page is there, or has drawn what it was asked to.
    /// `true`: it keeps its content back until it is shown.
    pub fn dashboard_ready(&mut self) -> (bool, Vec<Step>) {
        match self.phase {
            Phase::Leaving => (self.instead, vec![]),
            Phase::Left { closing } => (false, self.close(closing)),
            _ => (false, vec![]),
        }
    }

    fn close(&mut self, closing: bool) -> Vec<Step> {
        self.phase = Phase::Left { closing: true };
        if closing {
            vec![]
        } else {
            vec![Step::CloseTerminals]
        }
    }

    /// A page took too long. `turn` is the one its timer was started in.
    pub fn late(&mut self, turn: u32) -> Vec<Step> {
        match self.phase {
            _ if turn != self.turn => vec![],
            Phase::Entering { .. } => self.settled(),
            Phase::Leaving => self.left(),
            Phase::Left { closing } => self.close(closing),
            Phase::Closed | Phase::Open => vec![],
        }
    }

    /// Something else has shown the dashboard, such as the tray or a new draft.
    pub fn dashboard_shown(&mut self) {
        self.instead = false;
    }

    /// The dashboard says this each time it goes for the terminals.
    pub fn dashboard_unsent(&mut self, unsent: bool) {
        self.unsent = unsent;
    }

    /// The dashboard was closed.
    pub fn dashboard_gone(&mut self) {
        self.instead = false;
    }

    /// The terminals window was closed, by the person or by us.
    pub fn terminals_gone(&mut self) -> Vec<Step> {
        let was = std::mem::take(&mut self.phase);
        let instead = std::mem::take(&mut self.instead);
        match (was, self.again.take()) {
            (Phase::Left { .. }, Some(Again::Open)) => self.enter(instead),
            (Phase::Left { .. }, Some(Again::Ask)) => {
                self.instead = instead;
                let mut steps = self.ask();
                if instead {
                    steps.push(Step::HideDashboard);
                }
                steps
            }
            (Phase::Entering { .. } | Phase::Open, _) if instead => {
                // Closing it would throw that work away.
                vec![if self.unsent {
                    Step::ShowDashboard
                } else {
                    Step::CloseDashboard
                }]
            }
            (Phase::Leaving, _) => vec![Step::ShowDashboard],
            _ => vec![],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Step::*;
    use super::*;

    const NOTHING: [Step; 0] = [];

    /// Terminals pressed in the dashboard, and the page has opened.
    fn open() -> Stage {
        let mut stage = Stage::default();
        assert_eq!(stage.open(true), [BuildTerminals]);
        assert!(stage.entrance().is_some());
        assert_eq!(stage.show(), [ShowTerminals]);
        assert_eq!(stage.settled(), [Shadow, HideDashboard]);
        stage
    }

    #[test]
    fn the_terminals_take_the_dashboards_place_and_give_it_back() {
        let mut stage = open();
        assert!(stage.is_instead());
        assert!(stage.leave(false));
        assert!(stage.dashboard_ready().0, "it comes up without its content");
        assert_eq!(stage.left(), [ShowDashboard]);
        assert!(!stage.is_instead());
        assert_eq!(stage.dashboard_ready(), (false, vec![CloseTerminals]));
        assert_eq!(stage.terminals_gone(), NOTHING);
        assert_eq!(stage.open(true), [BuildTerminals]);
    }

    #[test]
    fn the_supernova_is_seen_once_and_never_for_the_question() {
        let mut stage = Stage::default();
        assert_eq!(stage.ask(), [OpenTerminals]);
        assert_eq!(stage.entrance(), None);
        stage.terminals_gone();
        stage.open(true);
        assert_eq!(stage.entrance(), Some(true));
        stage.show();
        stage.settled();
        stage.terminals_gone();
        stage.open(true);
        assert_eq!(stage.entrance(), Some(false));
    }

    #[test]
    fn a_double_click_opens_one_window() {
        let mut stage = Stage::default();
        assert_eq!(stage.open(true), [BuildTerminals]);
        assert_eq!(stage.open(true), NOTHING);
        assert!(stage.entrance().is_some());
        assert_eq!(stage.open(true), NOTHING);
        assert_eq!(stage.show(), [ShowTerminals]);
        assert_eq!(stage.open(true), NOTHING);
        assert_eq!(stage.settled(), [Shadow, HideDashboard]);
    }

    #[test]
    fn terminals_that_are_open_come_forward_and_the_dashboard_goes() {
        let mut stage = open();
        stage.dashboard_shown();
        assert!(!stage.is_instead());
        assert_eq!(stage.open(true), [ShowTerminals, HideDashboard]);
        assert!(stage.is_instead());
        // From the tray, without a dashboard.
        assert_eq!(stage.open(false), [ShowTerminals]);
        assert!(stage.is_instead());
    }

    #[test]
    fn from_the_tray_without_a_dashboard_none_is_hidden() {
        let mut stage = Stage::default();
        assert_eq!(stage.open(false), [BuildTerminals]);
        assert!(stage.entrance().is_some());
        stage.show();
        assert_eq!(stage.settled(), [Shadow]);
        assert_eq!(stage.terminals_gone(), NOTHING);
    }

    #[test]
    fn back_during_the_entrance_gives_the_place_back() {
        let mut stage = Stage::default();
        stage.open(true);
        // Nobody can press a button in a window that is not there yet.
        assert!(!stage.leave(true));
        stage.entrance();
        assert!(!stage.leave(true));
        stage.show();
        assert!(stage.leave(true));
        // The page of the entrance may still say this.
        assert_eq!(stage.settled(), NOTHING);
        assert!(!stage.leave(true), "a second press");
        assert_eq!(stage.left(), [ShowDashboard]);
        assert_eq!(stage.left(), NOTHING);
    }

    #[test]
    fn closing_the_terminals_closes_the_dashboard_they_stood_for() {
        assert_eq!(open().terminals_gone(), [CloseDashboard]);
        // Also while they are still opening.
        let mut stage = Stage::default();
        stage.open(true);
        assert_eq!(stage.terminals_gone(), [CloseDashboard]);
        // Not a dashboard that something else has shown.
        let mut stage = open();
        stage.dashboard_shown();
        assert_eq!(stage.terminals_gone(), NOTHING);
        // Someone who was on the way back gets there.
        let mut stage = open();
        stage.leave(false);
        assert_eq!(stage.terminals_gone(), [ShowDashboard]);
    }

    #[test]
    fn a_dashboard_with_unsent_work_comes_back_when_the_terminals_are_closed() {
        let mut stage = open();
        stage.dashboard_unsent(true);
        assert_eq!(stage.terminals_gone(), [ShowDashboard]);
        assert!(!stage.is_instead());
        // Also while they are still opening.
        let mut stage = Stage::default();
        stage.open(true);
        stage.dashboard_unsent(true);
        assert_eq!(stage.terminals_gone(), [ShowDashboard]);
        // The work was sent before it went the next time.
        stage.open(true);
        stage.dashboard_unsent(false);
        assert_eq!(stage.terminals_gone(), [CloseDashboard]);
        // One that something else has shown is there already.
        let mut stage = open();
        stage.dashboard_unsent(true);
        stage.dashboard_shown();
        assert_eq!(stage.terminals_gone(), NOTHING);
    }

    #[test]
    fn keebye_opened_again_brings_the_terminals_if_they_are_all_there_is() {
        let mut stage = open();
        assert!(stage.comes_forward(true));
        stage.dashboard_shown();
        assert!(!stage.comes_forward(true));
        // The dashboard was closed. Another one would lie over the terminals.
        assert!(stage.comes_forward(false));
        // From the tray, still opening.
        let mut stage = Stage::default();
        assert!(!stage.comes_forward(false));
        stage.open(false);
        assert!(stage.comes_forward(false));
        // On the way back the dashboard comes anyway.
        let mut stage = open();
        stage.leave(false);
        assert!(!stage.comes_forward(false));
        stage.left();
        assert!(!stage.comes_forward(false));
    }

    #[test]
    fn the_question_ends_every_movement_and_stands_in_front() {
        assert_eq!(Stage::default().ask(), [OpenTerminals]);
        // Before the page has asked how to come in, and in the middle of it.
        let mut stage = Stage::default();
        stage.open(true);
        assert_eq!(stage.ask(), [ShowTerminals, Shadow, HideDashboard]);
        assert_eq!(stage.entrance(), None);
        let mut stage = Stage::default();
        stage.open(true);
        stage.entrance();
        stage.show();
        assert_eq!(stage.ask(), [ShowTerminals, Shadow, HideDashboard]);
        assert_eq!(stage.settled(), NOTHING);
        assert_eq!(stage.ask(), [ShowTerminals]);
        // On the way back.
        stage.leave(false);
        assert_eq!(stage.ask(), [ShowTerminals, Shadow, HideDashboard]);
        assert_eq!(stage.left(), NOTHING);
        assert!(stage.leave(false), "after Cancel");
        // The dashboard is back, and the window behind it still there.
        stage.left();
        assert_eq!(stage.ask(), [ShowTerminals, Shadow]);
        assert_eq!(stage.dashboard_ready(), (false, vec![]));
    }

    #[test]
    fn a_question_after_a_quick_way_back_leaves_no_empty_dashboard() {
        // The dashboard is still on the screen, without its content.
        let mut stage = Stage::default();
        stage.open(true);
        stage.entrance();
        stage.show();
        assert!(stage.leave(true));
        assert_eq!(stage.ask(), [ShowTerminals, Shadow, HideDashboard]);
        assert!(stage.is_instead());
    }

    #[test]
    fn a_question_while_the_window_closes_opens_a_new_one() {
        let mut stage = open();
        stage.leave(false);
        stage.left();
        stage.dashboard_ready();
        assert_eq!(stage.ask(), NOTHING);
        assert_eq!(stage.terminals_gone(), [OpenTerminals]);
        // Terminals pressed after Quit. The question is still to be answered.
        let mut stage = open();
        stage.leave(false);
        stage.left();
        stage.dashboard_ready();
        stage.ask();
        assert_eq!(stage.open(true), NOTHING);
        assert_eq!(stage.terminals_gone(), [OpenTerminals, HideDashboard]);
        assert!(stage.is_instead());
    }

    #[test]
    fn terminals_pressed_right_after_the_way_back_open_again() {
        let mut stage = open();
        stage.leave(false);
        assert_eq!(stage.open(false), NOTHING, "one movement at a time");
        stage.left();
        assert_eq!(stage.open(true), [CloseTerminals]);
        assert_eq!(stage.open(true), NOTHING);
        assert_eq!(stage.terminals_gone(), [BuildTerminals]);
        assert_eq!(stage.entrance(), Some(false));
    }

    #[test]
    fn a_dashboard_that_something_else_shows_stays() {
        // While the terminals open.
        let mut stage = Stage::default();
        stage.open(true);
        stage.dashboard_shown();
        stage.entrance();
        assert_eq!(stage.show(), [ShowTerminals]);
        assert_eq!(stage.settled(), [Shadow]);
        // While they are on the way back.
        let mut stage = open();
        stage.leave(false);
        stage.dashboard_shown();
        assert!(!stage.dashboard_ready().0, "with its content");
        assert_eq!(stage.left(), [ShowDashboard]);
    }

    #[test]
    fn a_page_that_never_answers_leaves_a_window_on_the_screen() {
        let mut stage = Stage::default();
        stage.open(true);
        assert_eq!(
            stage.late(stage.turn()),
            [ShowTerminals, Shadow, HideDashboard]
        );
        assert_eq!(stage.entrance(), None);
        // It forgot to say that it is ready.
        let mut stage = Stage::default();
        stage.open(true);
        stage.entrance();
        assert_eq!(stage.settled(), [ShowTerminals, Shadow, HideDashboard]);
        // It fell silent after it was shown.
        let mut stage = Stage::default();
        stage.open(true);
        stage.entrance();
        stage.show();
        assert_eq!(stage.late(stage.turn()), [Shadow, HideDashboard]);
        // On the way back.
        stage.leave(false);
        assert_eq!(stage.late(stage.turn()), [ShowDashboard]);
        assert_eq!(stage.late(stage.turn()), [CloseTerminals]);
        assert_eq!(stage.late(stage.turn()), NOTHING);
    }

    #[test]
    fn every_wait_for_a_page_ends() {
        let mut stage = Stage::default();
        assert_eq!(stage.patience(), None);
        stage.open(true);
        assert_eq!(stage.patience(), Some(PATIENCE));
        stage.show();
        assert_eq!(stage.patience(), Some(PATIENCE));
        stage.settled();
        assert_eq!(stage.patience(), None);
        stage.leave(false);
        assert_eq!(stage.patience(), Some(PATIENCE * 2));
        assert!(stage.leaves(stage.turn()));
        let turn = stage.turn();
        stage.left();
        assert!(!stage.leaves(turn));
        assert_eq!(stage.patience(), Some(COVERED));
    }

    #[test]
    fn a_timer_of_an_earlier_movement_does_nothing() {
        let mut stage = Stage::default();
        stage.open(true);
        let first = stage.turn();
        stage.entrance();
        stage.show();
        // A page that took long to start still has its time to open.
        assert_eq!(stage.late(first), NOTHING);
        stage.settled();
        assert_eq!(stage.late(first), NOTHING);
        stage.leave(false);
        assert_eq!(stage.late(first), NOTHING);
        stage.left();
        stage.dashboard_ready();
        stage.terminals_gone();
        stage.open(true);
        assert_eq!(stage.late(first), NOTHING);
    }

    #[test]
    fn a_page_that_took_long_to_start_has_its_full_time_from_then_on() {
        let mut stage = Stage::default();
        stage.open(true);
        let pressed = stage.turn();
        stage.entrance();
        assert_eq!(stage.late(pressed), NOTHING);
        assert_eq!(stage.patience(), Some(PATIENCE));
        assert_eq!(
            stage.late(stage.turn()),
            [ShowTerminals, Shadow, HideDashboard]
        );
    }

    #[test]
    fn a_window_that_could_not_be_made_changes_nothing() {
        let mut stage = Stage::default();
        stage.open(true);
        stage.failed();
        assert!(!stage.is_instead());
        assert_eq!(stage.open(true), [BuildTerminals]);
        // The dashboard could not be made for the way back.
        let mut stage = open();
        stage.leave(false);
        assert_eq!(stage.stay(), [Shadow, HideDashboard]);
        assert!(stage.is_instead());
        assert!(stage.leave(false));
    }

    /// Both windows as a person could see them.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Window {
        None,
        Hidden,
        Shown,
    }

    /// Everything that can happen, in any order.
    #[derive(Clone, Copy, Debug)]
    enum Event {
        Press,
        Tray,
        Quit,
        PageAsks,
        PageShows,
        PageSettled,
        PageLeaves,
        PageLeft,
        DashboardReady,
        Draft,
        Unsent,
        PersonClosesTerminals,
        PersonClosesDashboard,
        Destroyed,
        Late,
    }
    use Event::*;
    const EVENTS: [Event; 15] = [
        Press,
        Tray,
        Quit,
        PageAsks,
        PageShows,
        PageSettled,
        PageLeaves,
        PageLeft,
        DashboardReady,
        Draft,
        Unsent,
        PersonClosesTerminals,
        PersonClosesDashboard,
        Destroyed,
        Late,
    ];

    /// Takes the steps as `stage.rs` does.
    struct Desktop {
        stage: Stage,
        terminals: Window,
        dashboard: Window,
        /// The dashboard shows more than its plain ground.
        content: bool,
        /// The system has been told to close the terminals window.
        closing: bool,
    }

    impl Desktop {
        fn new() -> Self {
            Self {
                stage: Stage::default(),
                terminals: Window::None,
                dashboard: Window::Shown,
                content: true,
                closing: false,
            }
        }

        fn take(&mut self, steps: Vec<Step>) {
            for step in steps {
                match step {
                    BuildTerminals | OpenTerminals => {
                        assert_eq!(self.terminals, Window::None, "two windows with one name");
                        self.content &= step == OpenTerminals || !self.stage.is_instead();
                        self.terminals = if step == OpenTerminals {
                            Window::Shown
                        } else {
                            Window::Hidden
                        };
                    }
                    ShowTerminals => {
                        assert_ne!(self.terminals, Window::None);
                        self.terminals = Window::Shown;
                    }
                    Shadow => assert_eq!(self.terminals, Window::Shown),
                    CloseTerminals => {
                        assert!(!self.closing);
                        self.closing = true;
                    }
                    ShowDashboard => (self.dashboard, self.content) = (Window::Shown, true),
                    HideDashboard => {
                        self.content = false;
                        if self.dashboard == Window::Shown {
                            self.dashboard = Window::Hidden;
                        }
                    }
                    CloseDashboard => {
                        self.dashboard = Window::None;
                        self.stage.dashboard_gone();
                    }
                }
            }
        }

        /// `false` if this cannot happen now.
        fn happens(&mut self, event: Event) -> bool {
            let visible = self.dashboard == Window::Shown;
            let there = self.terminals != Window::None;
            let steps = match event {
                Press if visible => {
                    self.content = false;
                    self.stage.open(true)
                }
                Tray => self.stage.open(visible),
                Quit => self.stage.ask(),
                PageAsks if there => {
                    self.stage.entrance();
                    vec![]
                }
                PageShows if there => self.stage.show(),
                PageSettled if there => self.stage.settled(),
                PageLeaves if there => {
                    if self.stage.leave(visible) && self.dashboard == Window::None {
                        self.dashboard = Window::Hidden;
                    }
                    vec![]
                }
                PageLeft if there => self.stage.left(),
                DashboardReady if self.dashboard != Window::None => self.stage.dashboard_ready().1,
                Draft => {
                    (self.dashboard, self.content) = (Window::Shown, true);
                    self.stage.dashboard_shown();
                    vec![]
                }
                Unsent if self.dashboard != Window::None => {
                    self.stage.dashboard_unsent(true);
                    vec![]
                }
                PersonClosesTerminals if self.terminals == Window::Shown => self.destroyed(),
                Destroyed if self.closing => self.destroyed(),
                PersonClosesDashboard if visible => {
                    self.dashboard = Window::None;
                    self.stage.dashboard_gone();
                    vec![]
                }
                Late => self.stage.late(self.stage.turn()),
                _ => return false,
            };
            self.take(steps);
            true
        }

        fn destroyed(&mut self) -> Vec<Step> {
            (self.terminals, self.closing) = (Window::None, false);
            self.stage.terminals_gone()
        }

        /// Time passes, and no page answers any more.
        fn rest(&mut self) {
            for _ in 0..4 {
                self.happens(Late);
                self.happens(Destroyed);
            }
        }
    }

    /// One more than this many events in a row.
    const DEPTH: usize = 4;

    #[test]
    fn no_order_of_events_leaves_a_window_out_of_sight() {
        // Each round tries every event after each of the orders so far.
        fn walk(before: &mut Vec<Event>, more: usize) {
            for event in EVENTS {
                before.push(event);
                let mut desktop = Desktop::new();
                let mut possible = true;
                for &event in before.iter() {
                    possible = desktop.happens(event);
                }
                if possible {
                    if more > 0 {
                        walk(before, more - 1);
                    }
                    desktop.rest();
                    let Desktop {
                        stage,
                        terminals,
                        dashboard,
                        content,
                        closing,
                    } = &desktop;
                    let shown = [terminals, dashboard].contains(&&Window::Shown);
                    let hidden = [terminals, dashboard].contains(&&Window::Hidden);
                    assert!(shown || !hidden, "nothing to be seen after {before:?}");
                    assert!(!closing);
                    assert!(
                        *content || *dashboard != Window::Shown,
                        "an empty dashboard after {before:?}"
                    );
                    assert_ne!(*terminals, Window::Hidden, "{before:?}");
                    assert_eq!(
                        stage.is_instead(),
                        *dashboard == Window::Hidden,
                        "{before:?}"
                    );
                    let resting = if *terminals == Window::None {
                        Phase::Closed
                    } else {
                        Phase::Open
                    };
                    assert_eq!(stage.phase, resting, "{before:?}");
                }
                before.pop();
            }
        }
        walk(&mut Vec::new(), DEPTH);
    }
}
