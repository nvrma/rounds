//! State and the event loop.

use std::cell::RefCell;
use std::collections::HashSet;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::DefaultTerminal;
use ratatui::layout::{Position, Rect};
use tokio::sync::Semaphore;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use crate::checks::{self, Problem, Report, Severity};
use crate::ignore::{self, Ignored};
use crate::list::{Address, List};
use crate::machines::{self, Machine, Source, State};
use crate::onboarding::{Setup, Step};
use crate::probe::{self, Failure, Target};

/// A full round of checks this often, while rounds is open.
pub const ROUND_EVERY: Duration = Duration::from_secs(5 * 60);
/// How many machines are checked at once.
const PARALLEL: usize = 8;

#[derive(Debug, Clone)]
pub struct Row {
    pub machine: usize,
    pub problem: Problem,
    /// Set aside: ignored, or put off until later.
    pub ignored: bool,
}

/// Something that needed you and doesn't any more, since rounds started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done {
    pub machine: String,
    pub title: String,
    /// Unix time it was seen gone.
    pub at: i64,
    /// A fix from rounds ran for it.
    pub fixed: bool,
}

#[derive(Debug, Clone)]
pub enum Popup {
    Details {
        machine: String,
        problem: Problem,
        output: Option<Result<String, String>>,
        scroll: u16,
    },
    Confirm {
        machine: String,
        problem: Problem,
    },
    /// What rounds knows about one machine, and what it can check there.
    Machine {
        name: String,
        scroll: u16,
    },
    /// Add a machine: its address, then a name.
    Add(AddForm),
    /// Take a machine off the list.
    Remove {
        name: String,
        added: bool,
    },
    Help,
}

#[derive(Debug, Clone, Default)]
pub struct AddForm {
    pub address: String,
    pub name: String,
    /// 0 is the address, 1 the name.
    pub field: u8,
    /// You typed the name yourself, so stop guessing it.
    pub named: bool,
    pub error: Option<String>,
}

/// What a click on part of the screen does. The drawing code marks these
/// areas as it draws, so a click always matches what's on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// A machine in the strip: 0 is "all".
    Machine(usize),
    /// A problem, by its place in the queue.
    Row(usize),
    /// The same as pressing this key.
    Key(KeyCode),
    /// A field of the add form.
    Field(u8),
    /// The queue, for the scroll wheel.
    Queue,
    /// A machine in the setup list, by its place.
    Pick(usize),
    /// Inside a popup, where a click does nothing.
    Card,
}

#[derive(Debug, Clone, Copy)]
pub struct Hit {
    pub area: Rect,
    pub act: Act,
    /// Drawn on a popup: only these count while a popup is open.
    pub popup: bool,
}

pub enum Msg {
    Input(Event),
    Machines(Vec<Machine>),
    Probed { name: String, result: Result<String, Failure> },
    Looked { name: String, key: String, result: Result<String, String> },
}

/// Something to run in this terminal, with the screen handed back.
#[derive(Debug, Clone)]
pub struct Run {
    pub machine: String,
    /// None opens a shell.
    pub command: Option<String>,
    /// Run it on this computer, not on the machine.
    pub here: bool,
    /// Log in again afterwards, for a change that needs a new login.
    pub relogin: bool,
}

pub struct App {
    pub machines: Vec<Machine>,
    /// Which machine the queue shows: 0 is all of them, then one per machine.
    pub machine_sel: usize,
    pub sel: usize,
    pub ignored: Ignored,
    pub show_ignored: bool,
    pub popup: Option<Popup>,
    /// The first-run setup, while it's on screen.
    pub setup: Option<Setup>,
    /// A short message in the footer, and when it was set.
    pub note: Option<(String, Instant)>,
    pub discovering: bool,
    pub last_round: Option<Instant>,
    /// What went away since rounds started, newest first.
    pub done: Vec<Done>,
    /// Problems you set aside since rounds started, to count the round.
    aside: HashSet<(String, String)>,
    /// Problems a fix ran for, until the next check of their machine.
    fixing: HashSet<(String, String)>,
    pub started: Instant,
    pub sock: PathBuf,
    pub quit: bool,
    pub pending: Option<Run>,
    /// Where the last frame put things you can click.
    pub hits: RefCell<Vec<Hit>>,
    /// The last left click, to tell a double click.
    last_click: Option<(Instant, Act)>,
    tx: UnboundedSender<Msg>,
    sem: Arc<Semaphore>,
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Apply one probe's outcome to its machine.
pub fn apply(m: &mut Machine, result: Result<String, Failure>, at: i64) {
    match result {
        Ok(out) => {
            let r = Report::parse(&out);
            m.problems = checks::problems(&r, at);
            m.system = Some(r.system());
            m.state = State::Checked;
            m.report = Some(r);
        }
        Err(f) => {
            m.problems.clear();
            m.state = State::Failed(f);
        }
    }
    m.checked_at = Some(at);
}

/// Everything about a machine that needs you, with its key and title.
fn open_on(m: &Machine, ignored: &Ignored) -> Vec<(String, String)> {
    m.state_problem()
        .into_iter()
        .chain(m.problems.iter().cloned())
        .filter(|p| p.severity > Severity::Info && !ignored.contains(&m.name, &p.key))
        .map(|p| (p.key, p.title))
        .collect()
}

/// What went away between two looks at a machine. Only a finished check
/// counts: a machine that couldn't be checked hides its problems, it doesn't
/// solve them. Nor does a check that stopped part way.
pub fn gone(before: &[(String, String)], after: &Machine, ignored: &Ignored) -> Vec<(String, String)> {
    if after.state != State::Checked || !after.report.as_ref().is_some_and(|r| r.complete) {
        return Vec::new();
    }
    let now: HashSet<String> = open_on(after, ignored).into_iter().map(|(k, _)| k).collect();
    before.iter().filter(|(k, _)| !now.contains(k)).cloned().collect()
}

/// Every problem of these machines, most urgent first, then in machine order.
pub fn rows_of(machines: &[Machine], only: Option<usize>, ignored: &Ignored, show_ignored: bool) -> Vec<Row> {
    let mut rows = Vec::new();
    for (i, m) in machines.iter().enumerate() {
        if only.is_some_and(|o| o != i) {
            continue;
        }
        for p in m.state_problem().into_iter().chain(m.problems.iter().cloned()) {
            let ig = ignored.contains(&m.name, &p.key);
            if ig && !show_ignored {
                continue;
            }
            rows.push(Row { machine: i, problem: p, ignored: ig });
        }
    }
    // Set-aside ones sink to the bottom.
    rows.sort_by(|a, b| a.ignored.cmp(&b.ignored).then(b.problem.severity.cmp(&a.problem.severity)));
    rows
}

impl App {
    pub fn new(tx: UnboundedSender<Msg>, sock: PathBuf) -> Self {
        Self {
            machines: Vec::new(),
            machine_sel: 0,
            sel: 0,
            ignored: Ignored::load(),
            show_ignored: false,
            popup: None,
            setup: None,
            note: None,
            discovering: false,
            last_round: None,
            done: Vec::new(),
            aside: HashSet::new(),
            fixing: HashSet::new(),
            started: Instant::now(),
            sock,
            quit: false,
            pending: None,
            hits: RefCell::new(Vec::new()),
            last_click: None,
            tx,
            sem: Arc::new(Semaphore::new(PARALLEL)),
        }
    }

    pub fn only(&self) -> Option<usize> {
        self.machine_sel.checked_sub(1)
    }

    pub fn rows(&self) -> Vec<Row> {
        rows_of(&self.machines, self.only(), &self.ignored, self.show_ignored)
    }

    pub fn selected(&self) -> Option<Row> {
        self.rows().into_iter().nth(self.sel)
    }

    /// Problems that need you (not set aside), on all machines.
    pub fn open_count(&self) -> usize {
        self.machines.iter().map(|m| open_on(m, &self.ignored).len()).sum()
    }

    /// This round so far: how many you dealt with, out of how many.
    pub fn progress(&self) -> (usize, usize) {
        let handled = self.done.len() + self.aside.len();
        (handled, handled + self.open_count())
    }

    pub fn checking(&self) -> usize {
        self.machines.iter().filter(|m| matches!(m.state, State::Checking | State::Waiting)).count()
    }

    /// The last time every machine was checked, as Unix time.
    pub fn checked_at(&self) -> Option<i64> {
        self.machines.iter().filter_map(|m| m.checked_at).min()
    }

    /// Every machine on screen has been checked at least once, so an empty
    /// queue means that nothing needs you.
    pub fn sure(&self) -> bool {
        let mut shown = self.machines.iter().enumerate().filter(|(i, _)| self.only().is_none_or(|o| o == *i));
        !self.machines.is_empty() && shown.all(|(_, m)| m.checked_at.is_some())
    }

    /// How long until the next round starts by itself.
    pub fn next_round(&self) -> Option<Duration> {
        self.last_round.map(|t| ROUND_EVERY.saturating_sub(t.elapsed()))
    }

    /// A frame counter for spinners.
    pub fn frame(&self) -> usize {
        (self.started.elapsed().as_millis() / 120) as usize
    }

    /// Mark an area of the screen as clickable. Called while drawing.
    pub fn hit(&self, area: Rect, act: Act, popup: bool) {
        if area.width > 0 && area.height > 0 {
            self.hits.borrow_mut().push(Hit { area, act, popup });
        }
    }

    pub fn say(&mut self, s: impl Into<String>) {
        self.note = Some((s.into(), Instant::now()));
    }

    pub fn find(&self, name: &str) -> Option<usize> {
        self.machines.iter().position(|m| m.name == name)
    }

    /// The machine the keys act on: the picked problem's, or the one shown.
    fn current_machine(&self) -> Option<usize> {
        self.selected().map(|r| r.machine).or(self.only())
    }

    /// Keep the same problem selected after the list changes.
    fn keep_selection<T>(&mut self, change: impl FnOnce(&mut Self) -> T) -> T {
        // At the top, stay at the top: the most urgent problem is what you want.
        let before = if self.sel == 0 && self.popup.is_none() {
            None
        } else {
            self.selected().map(|r| (self.machines[r.machine].name.clone(), r.problem.key))
        };
        let out = change(self);
        let rows = self.rows();
        if let Some((name, key)) = before
            && let Some(i) = rows.iter().position(|r| self.machines[r.machine].name == name && r.problem.key == key)
        {
            self.sel = i;
        }
        self.sel = self.sel.min(rows.len().saturating_sub(1));
        out
    }

    // ------------------------------------------------------------ rounds

    /// While setup is still asking which machines to check, nothing is checked.
    fn holding(&self) -> bool {
        self.setup.as_ref().is_some_and(|s| s.step != Step::FirstRound)
    }

    /// Find the machines again, then check them all.
    pub fn start_round(&mut self) {
        if self.discovering {
            return;
        }
        self.discovering = true;
        self.last_round = Some(Instant::now());
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let _ = tx.send(Msg::Machines(machines::discover().await));
        });
    }

    pub fn got_machines(&mut self, found: Vec<Machine>) {
        self.discovering = false;
        self.keep_selection(|app| {
            let old = std::mem::take(&mut app.machines);
            app.machines = found
                .into_iter()
                .map(|mut m| {
                    if let Some(prev) = old.iter().find(|o| o.name == m.name && o.target == m.target) {
                        if m.probeable() {
                            m.state = prev.state.clone();
                        }
                        m.problems = prev.problems.clone();
                        m.system = prev.system.clone();
                        m.report = prev.report.clone();
                        m.checked_at = prev.checked_at;
                    }
                    m
                })
                .collect();
            app.machine_sel = app.machine_sel.min(app.machines.len());
        });
        if let Some(s) = &mut self.setup {
            s.found = true;
            s.sel = s.sel.min(self.machines.len().saturating_sub(1));
        }
        for i in 0..self.machines.len() {
            self.probe(i);
        }
    }

    pub fn probe(&mut self, i: usize) {
        if self.holding() {
            return;
        }
        let Some(m) = self.machines.get_mut(i) else { return };
        if !m.probeable() {
            m.problems.clear();
            m.checked_at = Some(now());
            return;
        }
        m.state = State::Checking;
        let (name, target, sock, tx, sem) =
            (m.name.clone(), m.target.clone(), self.sock.clone(), self.tx.clone(), self.sem.clone());
        tokio::spawn(async move {
            let _permit = sem.acquire().await;
            let result = probe::probe(&target, &sock, true).await;
            let _ = tx.send(Msg::Probed { name, result });
        });
    }

    fn look(&mut self, name: &str, problem: &Problem) {
        let (Some(i), Some(cmd)) = (self.find(name), problem.look.clone()) else { return };
        let (target, sock, tx) = (self.machines[i].target.clone(), self.sock.clone(), self.tx.clone());
        let (name, key) = (name.to_string(), problem.key.clone());
        tokio::spawn(async move {
            let result = probe::look(&target, &sock, &cmd).await;
            let _ = tx.send(Msg::Looked { name, key, result });
        });
    }

    /// A machine's check came back: update it, and note what went away.
    pub fn probed(&mut self, name: &str, result: Result<String, Failure>) {
        let Some(i) = self.find(name) else { return };
        let before = open_on(&self.machines[i], &self.ignored);
        let was_checked = self.machines[i].checked_at.is_some();
        self.keep_selection(|app| apply(&mut app.machines[i], result, now()));
        let m = &self.machines[i];
        if was_checked {
            for (key, title) in gone(&before, m, &self.ignored) {
                let fixed = self.fixing.remove(&(name.to_string(), key));
                self.done.insert(0, Done { machine: name.to_string(), title, at: now(), fixed });
            }
        }
        // A fix that ran but didn't clear its problem.
        let still: Vec<String> = open_on(m, &self.ignored)
            .into_iter()
            .filter(|(k, _)| self.fixing.contains(&(name.to_string(), k.clone())))
            .map(|(_, t)| t)
            .collect();
        if let Some(t) = still.first() {
            self.say(format!("The fix ran, but \"{t}\" is still there on {name}. Enter shows what rounds sees."));
        }
        self.fixing.retain(|(m, _)| m != name);
    }

    pub fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Input(Event::Key(k)) if k.kind != KeyEventKind::Release => self.key(k),
            Msg::Input(Event::Mouse(m)) => self.mouse(m),
            // A paste goes into the add form, as if typed.
            Msg::Input(Event::Paste(text)) => {
                if let Some(Popup::Add(_)) = &self.popup {
                    for c in text.chars().filter(|c| !c.is_control()) {
                        self.key(KeyEvent::from(KeyCode::Char(c)));
                    }
                }
            }
            Msg::Input(_) => {}
            Msg::Machines(found) => self.got_machines(found),
            Msg::Probed { name, result } => self.probed(&name, result),
            Msg::Looked { name, key, result } => {
                if let Some(Popup::Details { machine, problem, output, .. }) = &mut self.popup
                    && *machine == name
                    && problem.key == key
                {
                    *output = Some(result);
                }
            }
        }
    }

    pub fn tick(&mut self) {
        if self.last_round.is_none_or(|t| t.elapsed() >= ROUND_EVERY) && self.pending.is_none() {
            self.start_round();
        }
        if self.note.as_ref().is_some_and(|(_, t)| t.elapsed() > Duration::from_secs(6)) {
            self.note = None;
        }
    }

    // ------------------------------------------------------------- setup

    pub fn open_setup(&mut self) {
        self.popup = None;
        let mut s = Setup::new();
        s.found = !self.discovering && self.last_round.is_some();
        self.setup = Some(s);
    }

    /// Leave setup and start using rounds. Anything not checked yet is
    /// checked now.
    pub fn finish_setup(&mut self) {
        self.setup = None;
        crate::onboarding::mark_done();
        for i in 0..self.machines.len() {
            if matches!(self.machines[i].state, State::Waiting) {
                self.probe(i);
            }
        }
        self.machine_sel = 0;
        self.sel = 0;
    }

    /// From "your machines" to the first round: hide what you unticked, then
    /// check the rest.
    fn start_first_round(&mut self) {
        let Some(s) = &mut self.setup else { return };
        let skip: Vec<String> = s.skip.iter().cloned().collect();
        s.step = Step::FirstRound;
        s.sel = 0;
        let mut list = List::load();
        for name in &skip {
            if let Err(e) = list.remove(name) {
                self.say(e);
            }
            if let Some(i) = self.find(name) {
                self.machines.remove(i);
            }
        }
        if !skip.is_empty() {
            let n = skip.len();
            self.say(format!(
                "Left out {n} machine{}. rounds unhide <name> brings one back.",
                if n == 1 { "" } else { "s" }
            ));
        }
        // The choices are saved now, so quitting during the first round
        // doesn't bring the welcome back next time.
        crate::onboarding::mark_done();
        for i in 0..self.machines.len() {
            if !matches!(self.machines[i].state, State::Checking) {
                self.probe(i);
            }
        }
    }

    fn setup_key(&mut self, k: KeyEvent) {
        let Some(s) = &mut self.setup else { return };
        match (s.step, k.code) {
            (_, KeyCode::Esc) => {
                self.finish_setup();
                self.say("Setup skipped. Press ? and then w to see it again.");
            }
            (_, KeyCode::Char('q')) => self.quit = true,
            (Step::Welcome, KeyCode::Enter | KeyCode::Right | KeyCode::Char('l' | ' ')) => s.step = Step::Machines,
            (Step::Machines, KeyCode::Left | KeyCode::Backspace | KeyCode::Char('h')) => s.step = Step::Welcome,
            (Step::Machines, KeyCode::Enter | KeyCode::Right | KeyCode::Char('l')) => self.start_first_round(),
            (Step::Machines, KeyCode::Char(' ' | 'x')) => {
                if let Some(m) = self.machines.get(s.sel) {
                    let name = m.name.clone();
                    if !s.skip.remove(&name) {
                        s.skip.insert(name);
                    }
                }
            }
            (Step::Machines, KeyCode::Char('a')) => self.popup = Some(Popup::Add(AddForm::default())),
            (Step::Machines, code) => {
                let len = self.machines.len();
                Self::move_by(&mut s.sel, len, code);
            }
            (Step::FirstRound, KeyCode::Enter | KeyCode::Right | KeyCode::Char('l')) => self.finish_setup(),
            _ => {}
        }
    }

    // -------------------------------------------------------------- keys

    fn open_details(&mut self, row: &Row) {
        let name = self.machines[row.machine].name.clone();
        let output = if row.problem.look.is_some() { None } else { Some(Ok(String::new())) };
        self.popup = Some(Popup::Details { machine: name.clone(), problem: row.problem.clone(), output, scroll: 0 });
        self.look(&name, &row.problem);
    }

    fn ask_fix(&mut self, machine: String, problem: Problem) {
        if problem.fix.is_none() {
            self.say("There's no one-key fix for this. Enter shows what to look at, s opens a shell.");
            return;
        }
        self.popup = Some(Popup::Confirm { machine, problem });
    }

    fn shell(&mut self, machine: String) {
        self.pending = Some(Run { machine, command: None, here: false, relogin: false });
    }

    /// `i` ignores for good, `z` puts off until tomorrow. Pressing either on a
    /// problem that's set aside brings it back.
    fn set_aside(&mut self, row: &Row, later: bool) {
        let name = self.machines[row.machine].name.clone();
        let key = row.problem.key.clone();
        let result = if later {
            self.ignored.later(&name, &key, now() + ignore::LATER)
        } else {
            self.ignored.toggle(&name, &key)
        };
        let title = &row.problem.title;
        match result {
            Ok(true) => {
                if row.problem.severity > Severity::Info {
                    self.aside.insert((name.clone(), key));
                }
                if later {
                    self.say(format!("\"{title}\" on {name} comes back tomorrow."));
                } else {
                    self.say(format!("Ignoring \"{title}\" on {name}. Press . to see what you set aside."));
                }
            }
            Ok(false) => {
                self.aside.remove(&(name.clone(), key));
                self.say(format!("\"{title}\" on {name} is back in the queue."));
            }
            Err(e) => self.say(format!("Couldn't save the ignore list: {e}")),
        }
        self.sel = self.sel.min(self.rows().len().saturating_sub(1));
    }

    fn open_machine(&mut self, i: usize) {
        if let Some(m) = self.machines.get(i) {
            self.popup = Some(Popup::Machine { name: m.name.clone(), scroll: 0 });
        }
    }

    fn ask_remove(&mut self, name: String) {
        let added = matches!(self.machines.iter().find(|m| m.name == name).map(|m| &m.source), Some(Source::Added(_)));
        self.popup = Some(Popup::Remove { name, added });
    }

    fn check_again(&mut self) {
        self.say("Checking every machine again.");
        self.last_round = None;
        self.start_round();
    }

    /// Show one machine's problems (0 shows all), wrapping around.
    fn show_machine(&mut self, to: usize) {
        self.machine_sel = to % (self.machines.len() + 1);
        self.sel = 0;
    }

    fn key(&mut self, k: KeyEvent) {
        if k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char('c') {
            self.quit = true;
            return;
        }
        if let Some(popup) = self.popup.clone() {
            self.popup_key(popup, k);
            return;
        }
        if self.setup.is_some() {
            self.setup_key(k);
            return;
        }
        let rows = self.rows();
        if Self::move_by(&mut self.sel, rows.len(), k.code) {
            return;
        }
        let row = rows.get(self.sel).cloned();
        let n = self.machines.len() + 1;
        match k.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('?') => self.popup = Some(Popup::Help),
            KeyCode::Char('r') => self.check_again(),
            KeyCode::Char('a') => self.popup = Some(Popup::Add(AddForm::default())),
            KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') => self.show_machine(self.machine_sel + 1),
            KeyCode::BackTab | KeyCode::Left | KeyCode::Char('h') => self.show_machine(self.machine_sel + n - 1),
            KeyCode::Char(c @ '0'..='9') => {
                let i = c as usize - '0' as usize;
                if i < n {
                    self.show_machine(i);
                }
            }
            KeyCode::Esc if self.machine_sel != 0 => self.show_machine(0),
            KeyCode::Char('.') => {
                self.keep_selection(|app| app.show_ignored = !app.show_ignored);
                let s = if self.show_ignored { "Showing what you set aside." } else { "Hiding what you set aside." };
                self.say(s);
            }
            KeyCode::Enter => match (&row, self.only()) {
                (Some(r), _) => self.open_details(r),
                (None, Some(i)) => self.open_machine(i),
                _ => {}
            },
            KeyCode::Char('f') => match row {
                Some(r) => self.ask_fix(self.machines[r.machine].name.clone(), r.problem),
                None => self.say("Nothing to fix."),
            },
            KeyCode::Char('i') | KeyCode::Char('z') => {
                if let Some(r) = &row {
                    self.set_aside(r, k.code == KeyCode::Char('z'));
                }
            }
            KeyCode::Char('s') => match self.current_machine() {
                Some(i) => self.shell(self.machines[i].name.clone()),
                None => self.say("Pick a machine first: tab goes through them."),
            },
            KeyCode::Char('m') => match self.current_machine() {
                Some(i) => self.open_machine(i),
                None => self.say("Pick a machine first: tab goes through them."),
            },
            KeyCode::Char('x') => match self.only() {
                Some(i) => self.ask_remove(self.machines[i].name.clone()),
                None => self.say("Show one machine first (tab), then x removes it."),
            },
            _ => {}
        }
    }

    fn move_by(sel: &mut usize, len: usize, k: KeyCode) -> bool {
        let last = len.saturating_sub(1);
        *sel = match k {
            KeyCode::Down | KeyCode::Char('j') => (*sel + 1).min(last),
            KeyCode::Up | KeyCode::Char('k') => sel.saturating_sub(1),
            KeyCode::Home | KeyCode::Char('g') => 0,
            KeyCode::End | KeyCode::Char('G') => last,
            KeyCode::PageDown => (*sel + 10).min(last),
            KeyCode::PageUp => sel.saturating_sub(10),
            _ => return false,
        };
        true
    }

    fn scroll(scroll: &mut u16, k: KeyCode) -> bool {
        *scroll = match k {
            KeyCode::Down | KeyCode::Char('j') => scroll.saturating_add(1),
            KeyCode::PageDown | KeyCode::Char(' ') => scroll.saturating_add(10),
            KeyCode::Up | KeyCode::Char('k') => scroll.saturating_sub(1),
            KeyCode::PageUp => scroll.saturating_sub(10),
            KeyCode::Home | KeyCode::Char('g') => 0,
            _ => return false,
        };
        true
    }

    fn popup_key(&mut self, popup: Popup, k: KeyEvent) {
        match popup {
            Popup::Help => match k.code {
                KeyCode::Char('w') => self.open_setup(),
                _ => self.popup = None,
            },
            Popup::Confirm { machine, problem } => match k.code {
                // Only a literal y runs a fix; Enter never does.
                KeyCode::Char('y') => {
                    self.popup = None;
                    self.fixing.insert((machine.clone(), problem.key.clone()));
                    let fix = problem.fix;
                    self.pending = Some(Run {
                        machine,
                        here: fix.as_ref().is_some_and(|f| f.here),
                        relogin: fix.as_ref().is_some_and(|f| f.relogin),
                        command: fix.map(|f| f.command),
                    });
                }
                KeyCode::Char('n') | KeyCode::Esc | KeyCode::Char('q') => {
                    self.popup = None;
                    self.say("Cancelled. Nothing was run.");
                }
                _ => {}
            },
            Popup::Details { machine, problem, .. } => match k.code {
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter => self.popup = None,
                KeyCode::Char('f') => self.ask_fix(machine, problem),
                KeyCode::Char('s') => {
                    self.popup = None;
                    self.shell(machine);
                }
                KeyCode::Char('m') => {
                    if let Some(i) = self.find(&machine) {
                        self.open_machine(i);
                    }
                }
                code => {
                    if let Some(Popup::Details { scroll, .. }) = &mut self.popup {
                        Self::scroll(scroll, code);
                    }
                }
            },
            Popup::Machine { name, .. } => match k.code {
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter => self.popup = None,
                KeyCode::Char('s') => {
                    self.popup = None;
                    self.shell(name);
                }
                KeyCode::Char('r') => {
                    if let Some(i) = self.find(&name) {
                        self.probe(i);
                        self.say(format!("Checking {name} again."));
                    }
                }
                KeyCode::Char('x') => self.ask_remove(name),
                code => {
                    if let Some(Popup::Machine { scroll, .. }) = &mut self.popup {
                        Self::scroll(scroll, code);
                    }
                }
            },
            Popup::Remove { name, added } => match k.code {
                KeyCode::Char('y') => {
                    self.popup = None;
                    self.remove(&name, added);
                }
                KeyCode::Char('n') | KeyCode::Esc | KeyCode::Char('q') => {
                    self.popup = None;
                    self.say("Cancelled. The machine stays.");
                }
                _ => {}
            },
            Popup::Add(form) => self.add_key(form, k),
        }
    }

    fn add_key(&mut self, mut form: AddForm, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Esc => {
                self.popup = None;
                return;
            }
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Down | KeyCode::Up => form.field = 1 - form.field.min(1),
            KeyCode::Enter if form.field == 0 && form.name.is_empty() => form.field = 1,
            KeyCode::Enter => return self.submit(form),
            KeyCode::Backspace => {
                if form.field == 0 {
                    form.address.pop();
                } else {
                    form.name.pop();
                    form.named = !form.name.is_empty();
                }
            }
            KeyCode::Char('u') if ctrl => {
                if form.field == 0 {
                    form.address.clear();
                } else {
                    form.name.clear();
                    form.named = false;
                }
            }
            KeyCode::Char(c) if !ctrl && !c.is_control() => {
                if form.field == 0 && form.address.chars().count() < 200 {
                    form.address.push(c);
                } else if form.field == 1 && form.name.chars().count() < 32 {
                    form.name.push(c);
                    form.named = true;
                }
            }
            _ => return,
        }
        if form.field == 0 && !form.named {
            form.name = Address::parse(&form.address).map(|a| a.suggested_name()).unwrap_or_default();
        }
        form.error = None;
        self.popup = Some(Popup::Add(form));
    }

    fn submit(&mut self, mut form: AddForm) {
        let taken: Vec<String> = self.machines.iter().map(|m| m.name.clone()).collect();
        let result = Address::parse(&form.address).and_then(|a| {
            List::load().add(form.name.trim(), form.address.trim(), &taken)?;
            Ok(a)
        });
        match result {
            Ok(a) => {
                self.popup = None;
                let (name, address) = (form.name.trim().to_string(), form.address.trim().to_string());
                self.machines.push(
                    Machine::new(name.clone(), Target::Ssh(a.dest()), address.clone())
                        .with_source(Source::Added(address)),
                );
                let i = self.machines.len() - 1;
                if let Some(s) = &mut self.setup {
                    s.sel = i;
                    self.say(format!("Added {name}."));
                    return;
                }
                self.machine_sel = i + 1;
                self.sel = 0;
                self.probe(i);
                self.say(format!("Added {name}. Checking it now."));
            }
            Err(e) => {
                form.error = Some(e);
                self.popup = Some(Popup::Add(form));
            }
        }
    }

    fn remove(&mut self, name: &str, added: bool) {
        match List::load().remove(name) {
            Ok(_) => {
                if let Some(i) = self.find(name) {
                    let m = self.machines.remove(i);
                    if let Some(d) = m.dest() {
                        probe::close(d, &self.sock);
                    }
                }
                self.machine_sel = 0;
                self.sel = 0;
                if added {
                    self.say(format!("Removed {name}."));
                } else {
                    self.say(format!("Hid {name}. To bring it back, run: rounds unhide {name}"));
                }
            }
            Err(e) => self.say(e),
        }
    }

    // ------------------------------------------------------------- mouse

    fn hit_at(&self, x: u16, y: u16) -> Option<Act> {
        let popup = self.popup.is_some();
        let p = Position::new(x, y);
        self.hits.borrow().iter().rev().find(|h| h.popup == popup && h.area.contains(p)).map(|h| h.act)
    }

    fn over_queue(&self, x: u16, y: u16) -> bool {
        let p = Position::new(x, y);
        self.hits.borrow().iter().any(|h| h.act == Act::Queue && !h.popup && h.area.contains(p))
    }

    fn mouse(&mut self, m: MouseEvent) {
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) => self.click(m.column, m.row),
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                let code = if m.kind == MouseEventKind::ScrollDown { KeyCode::Down } else { KeyCode::Up };
                if self.popup.is_some() {
                    if matches!(self.popup, Some(Popup::Details { .. } | Popup::Machine { .. })) {
                        self.key(KeyEvent::from(code));
                    }
                    return;
                }
                if self.setup.as_ref().is_some_and(|s| s.step == Step::Machines) || self.over_queue(m.column, m.row) {
                    self.key(KeyEvent::from(code));
                }
            }
            _ => {}
        }
    }

    fn click(&mut self, x: u16, y: u16) {
        let act = self.hit_at(x, y);
        let double = act.is_some_and(|a| {
            self.last_click.is_some_and(|(t, last)| last == a && t.elapsed() < Duration::from_millis(450))
        });
        self.last_click = act.map(|a| (Instant::now(), a));
        if let Some(popup) = &self.popup {
            match (popup, act) {
                (Popup::Help, Some(Act::Key(k))) => self.key(KeyEvent::from(k)),
                (Popup::Help, _) => self.popup = None,
                (_, Some(Act::Key(k))) => self.key(KeyEvent::from(k)),
                (Popup::Add(form), Some(Act::Field(f))) => {
                    let mut form = form.clone();
                    form.field = f;
                    self.popup = Some(Popup::Add(form));
                }
                (_, Some(_)) => {}
                // A click outside the popup closes it, as Esc does.
                (_, None) => self.key(KeyEvent::from(KeyCode::Esc)),
            }
            return;
        }
        match act {
            Some(Act::Machine(i)) => {
                let again = self.machine_sel == i;
                self.show_machine(i);
                if (again || double) && i > 0 {
                    self.open_machine(i - 1);
                }
            }
            Some(Act::Row(i)) => {
                let again = self.sel == i;
                self.sel = i;
                if (again || double)
                    && let Some(row) = self.selected()
                {
                    self.open_details(&row);
                }
            }
            Some(Act::Pick(i)) => {
                if let Some(s) = &mut self.setup {
                    s.sel = i;
                }
                self.key(KeyEvent::from(KeyCode::Char(' ')));
            }
            Some(Act::Key(k)) => self.key(KeyEvent::from(k)),
            _ => {}
        }
    }
}

// ------------------------------------------------------------------ loop

/// Reads keys on its own thread, and stops reading while a command owns the
/// terminal, so it never takes a key meant for ssh or sudo.
fn spawn_input(tx: UnboundedSender<Msg>, paused: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        loop {
            if paused.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            match crossterm::event::poll(Duration::from_millis(50)) {
                Ok(true) => {
                    let Ok(ev) = crossterm::event::read() else { continue };
                    if tx.send(Msg::Input(ev)).is_err() {
                        break;
                    }
                }
                Ok(false) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    });
}

/// Mouse clicks and the wheel, unless ROUNDS_NO_MOUSE is set (it keeps the
/// terminal's own text selection; most terminals also select with Shift).
static MOUSE: AtomicBool = AtomicBool::new(false);

pub fn mouse_on() {
    if std::env::var_os("ROUNDS_NO_MOUSE").is_none_or(|v| v.is_empty())
        && crossterm::execute!(
            std::io::stdout(),
            crossterm::event::EnableMouseCapture,
            crossterm::event::EnableBracketedPaste
        )
        .is_ok()
    {
        MOUSE.store(true, Ordering::SeqCst);
    }
}

pub fn mouse_off() {
    if MOUSE.swap(false, Ordering::SeqCst) {
        let _ = crossterm::execute!(
            std::io::stdout(),
            crossterm::event::DisableMouseCapture,
            crossterm::event::DisableBracketedPaste
        );
    }
}

/// Hand the terminal to a shell or a fix, then take it back.
fn run_here(terminal: &mut DefaultTerminal, app: &App, run: &Run) -> std::io::Result<Option<i32>> {
    let Some(m) = app.machines.iter().find(|m| m.name == run.machine) else { return Ok(None) };
    mouse_off();
    ratatui::restore();
    let mut out = std::io::stdout();
    let target = if run.here { Target::Local } else { m.target.clone() };
    let place = match &target {
        Target::Local => "this computer".to_string(),
        Target::Ssh(_) => m.name.clone(),
    };
    match &run.command {
        Some(cmd) => writeln!(out, "\n\x1b[1mrounds\x1b[0m · running on {place}\n\x1b[33m$ {cmd}\x1b[0m\n")?,
        None => writeln!(out, "\n\x1b[1mrounds\x1b[0m · opening a shell on {place}. Exit it to go back.\n")?,
    }
    out.flush()?;
    let status = probe::interactive(&target, &app.sock, run.command.as_deref()).status();
    let code = status.as_ref().ok().and_then(|s| s.code());
    if run.command.is_some() {
        match &status {
            Ok(s) if s.success() => writeln!(out, "\n\x1b[32m✓\x1b[0m finished")?,
            Ok(s) => writeln!(out, "\n\x1b[31m✗\x1b[0m stopped with exit code {}", s.code().unwrap_or(-1))?,
            Err(e) => writeln!(out, "\n\x1b[31m✗\x1b[0m couldn't start: {e}")?,
        }
        write!(out, "Press Enter to go back to rounds. ")?;
        out.flush()?;
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
    }
    crossterm::terminal::enable_raw_mode()?;
    crossterm::execute!(out, crossterm::terminal::EnterAlternateScreen)?;
    mouse_on();
    terminal.clear()?;
    Ok(code)
}

pub async fn run(terminal: &mut DefaultTerminal, setup: bool) -> anyhow::Result<()> {
    let sock = probe::runtime_dir()?;
    let (tx, mut rx) = unbounded_channel();
    let paused = Arc::new(AtomicBool::new(false));
    spawn_input(tx.clone(), paused.clone());
    let mut app = App::new(tx, sock);
    if setup {
        app.open_setup();
    }
    app.machines = vec![machines::local()];
    app.start_round();
    // Ctrl+C at a password prompt or in a fix is for that command. It shares
    // this terminal, so without this it would end rounds too.
    tokio::spawn(async { while tokio::signal::ctrl_c().await.is_ok() {} });
    let stop = told_to_stop();
    tokio::pin!(stop);
    // Fast enough for the spinners; drawing only sends what changed.
    let mut tick = tokio::time::interval(Duration::from_millis(150));
    let result = loop {
        app.hits.borrow_mut().clear();
        if let Err(e) = terminal.draw(|f| crate::ui::draw(f, &app)) {
            break Err(e.into());
        }
        tokio::select! {
            Some(msg) = rx.recv() => {
                app.handle(msg);
                // Take everything else that's waiting before drawing again.
                while let Ok(msg) = rx.try_recv() {
                    app.handle(msg);
                }
            }
            _ = tick.tick() => app.tick(),
            _ = &mut stop => app.quit = true,
        }
        if let Some(run) = app.pending.take() {
            paused.store(true, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(120)).await;
            let result = tokio::task::block_in_place(|| run_here(terminal, &app, &run));
            paused.store(false, Ordering::SeqCst);
            match result {
                Ok(Some(0)) if run.command.is_some() => app.say("Done. Checking the machine again."),
                Ok(_) if run.command.is_some() => {
                    app.say("The command didn't finish cleanly. Checking the machine again.")
                }
                Ok(_) => {}
                Err(e) => app.say(format!("Couldn't hand over the terminal: {e}")),
            }
            if let Some(i) = app.find(&run.machine) {
                if run.command.is_none()
                    && let Some(d) = app.machines[i].dest()
                {
                    probe::release_forwards(d, &app.sock);
                }
                if run.relogin
                    && let Some(d) = app.machines[i].dest()
                {
                    probe::close(d, &app.sock);
                }
                app.probe(i);
            }
        }
        if app.quit {
            break Ok(());
        }
    };
    for m in &app.machines {
        if let Some(d) = m.dest() {
            probe::close(d, &app.sock);
        }
    }
    result
}

/// Waits until the terminal window closes, or something asks rounds to end,
/// so the logins it shares are closed then too.
async fn told_to_stop() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let (Ok(mut closed), Ok(mut end)) = (signal(SignalKind::hangup()), signal(SignalKind::terminate())) {
            tokio::select! {
                _ = closed.recv() => {}
                _ = end.recv() => {}
            }
            return;
        }
    }
    std::future::pending().await
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn machine(name: &str) -> Machine {
        Machine::new(name, Target::Ssh(name.into()), "")
    }

    pub(crate) const FULL_DISK: &str = "@@disk\n/dev/sda 41152736 39880000 1272736 97% /\n@@end\n";

    #[test]
    fn rows_are_ordered_by_urgency() {
        let mut a = machine("a");
        apply(&mut a, Ok("@@updates\npkg|brew|git|\n@@end\n".into()), 0);
        let mut b = machine("b");
        apply(
            &mut b,
            Ok("@@disk\n/dev/sda 41152736 39880000 1272736 97% /\n@@services\nsvc|failed|x.service|X\n@@end\n".into()),
            0,
        );
        let mut c = machine("c");
        apply(&mut c, Err(probe::explain_ssh_error("Permission denied")), 0);
        let ms = vec![a, b, c];
        let ig = Ignored::at(None);
        let rows = rows_of(&ms, None, &ig, false);
        let got: Vec<_> = rows.iter().map(|r| (r.machine, r.problem.key.as_str())).collect();
        assert_eq!(got, [(1, "disk:/"), (1, "svc:x.service"), (2, "connection"), (0, "updates:brew")]);
        assert_eq!(rows_of(&ms, Some(0), &ig, false).len(), 1);
    }

    #[test]
    fn ignored_rows_hide_or_sink() {
        let mut a = machine("a");
        apply(&mut a, Ok("@@services\nsvc|failed|x.service|X\n@@reboot\nneeded=yes\n@@end\n".into()), 0);
        let dir = tempfile::tempdir().unwrap();
        let mut ig = Ignored::at(Some(dir.path().join("i")));
        ig.toggle("a", "svc:x.service").unwrap();
        let ms = vec![a];
        assert_eq!(
            rows_of(&ms, None, &ig, false).iter().map(|r| r.problem.key.as_str()).collect::<Vec<_>>(),
            ["reboot"]
        );
        let all = rows_of(&ms, None, &ig, true);
        assert_eq!(all.len(), 2);
        assert!(all[1].ignored && all[1].problem.key == "svc:x.service");
    }

    #[test]
    fn a_failed_check_replaces_old_problems() {
        let mut a = machine("a");
        apply(&mut a, Ok("@@reboot\nneeded=yes\n@@end\n".into()), 0);
        assert_eq!(a.problems.len(), 1);
        apply(&mut a, Err(probe::explain_ssh_error("Connection timed out")), 5);
        assert!(a.problems.is_empty());
        assert_eq!(a.state_problem().unwrap().title, "Can't reach it");
        assert_eq!(a.checked_at, Some(5));
    }

    #[test]
    fn only_a_finished_check_clears_problems() {
        let ig = Ignored::at(None);
        let mut a = machine("a");
        apply(&mut a, Ok(FULL_DISK.into()), 0);
        let before = open_on(&a, &ig);
        assert_eq!(before.len(), 1);
        let mut failed = a.clone();
        apply(&mut failed, Err(probe::explain_ssh_error("Connection timed out")), 1);
        assert!(gone(&before, &failed, &ig).is_empty(), "an unreachable machine solves nothing");
        apply(&mut a, Ok("@@end\n".into()), 2);
        assert_eq!(gone(&before, &a, &ig), before);
        // One that stopped part way may just not have got there.
        apply(&mut a, Ok("@@os\nkernel=Linux\n".into()), 3);
        assert!(gone(&before, &a, &ig).is_empty());
    }

    pub(crate) fn screen(app: &App, w: u16, h: u16) -> String {
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        app.hits.borrow_mut().clear();
        t.draw(|f| crate::ui::draw(f, app)).unwrap();
        let buf = t.backend().buffer().clone();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>().trim_end().to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub(crate) fn test_app() -> App {
        let (tx, _rx) = unbounded_channel();
        let mut app = App::new(tx, PathBuf::from("/nonexistent"));
        app.ignored = Ignored::at(None);
        let mut a = machine("nas");
        apply(&mut a, Ok(FULL_DISK.into()), 0);
        let mut b = machine("web");
        apply(&mut b, Ok("@@services\nsvc|failed|x.service|X\n@@reboot\nneeded=yes\n@@end\n".into()), 0);
        app.machines = vec![a, b];
        app
    }

    #[test]
    fn nothing_needs_you_only_once_everything_is_checked() {
        let mut app = test_app();
        app.machines.truncate(1);
        apply(&mut app.machines[0], Ok("@@os\nkernel=Linux\n@@end\n".into()), now());
        assert!(screen(&app, 120, 30).contains("✓ nothing needs you"));
        app.machines.push(machine("new"));
        app.machines[1].state = State::Checking;
        let s = screen(&app, 120, 30);
        assert!(!s.to_lowercase().contains("nothing needs you"), "{s}");
        // The one that has been checked can say so for itself.
        app.machine_sel = 1;
        assert!(screen(&app, 120, 30).contains("Nothing needs you on nas"));
    }

    pub(crate) fn click(app: &mut App, x: u16, y: u16) {
        app.mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        });
        app.last_click = None;
    }

    pub(crate) fn find(text: &str, needle: &str) -> (u16, u16) {
        for (y, line) in text.lines().enumerate() {
            if let Some(b) = line.find(needle) {
                return (line[..b].chars().count() as u16, y as u16);
            }
        }
        panic!("{needle:?} not on screen:\n{text}");
    }

    pub(crate) fn press(app: &mut App, code: KeyCode) {
        app.key(KeyEvent::from(code));
    }

    fn ch(app: &mut App, c: char) {
        press(app, KeyCode::Char(c));
    }

    #[test]
    fn the_queue_groups_problems_by_urgency() {
        let app = test_app();
        let s = screen(&app, 100, 30);
        assert!(s.contains("rounds"), "{s}");
        assert!(s.contains("needs you now"), "{s}");
        let (_, now) = find(&s, "needs you now");
        let (_, disk) = find(&s, "/ is 97% full");
        assert!(disk > now, "{s}");
        // The picked problem opens in place, with what to do about it.
        assert!(s.contains("1.3 GB free"), "{s}");
        assert!(s.contains("Enter shows what rounds sees"), "{s}");
        // One with a fix shows its exact command.
        let mut app = app;
        press(&mut app, KeyCode::Down);
        let s = screen(&app, 100, 30);
        assert!(s.contains("$ "), "the fix command shows under the picked problem:\n{s}");
        // No machines pane: machines are a strip across the top.
        let (_, strip) = find(&s, "web");
        assert!(strip < now, "{s}");
    }

    #[test]
    fn tab_and_numbers_show_one_machine() {
        let mut app = test_app();
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.only(), Some(0));
        assert!(app.rows().iter().all(|r| r.machine == 0));
        ch(&mut app, '2');
        assert_eq!(app.only(), Some(1));
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.only(), None, "tab wraps around to all machines");
        press(&mut app, KeyCode::BackTab);
        assert_eq!(app.only(), Some(1));
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.only(), None);
    }

    #[test]
    fn a_round_counts_what_went_away_and_what_you_set_aside() {
        let mut app = test_app();
        assert_eq!(app.progress(), (0, 3));
        // You fix the disk on nas; the next check doesn't find it.
        app.fixing.insert(("nas".into(), "disk:/".into()));
        app.probed("nas", Ok("@@end\n".into()));
        assert_eq!(app.done.len(), 1);
        assert!(app.done[0].fixed && app.done[0].machine == "nas");
        assert_eq!(app.progress(), (1, 3));
        // z puts the reboot off until tomorrow.
        let i = app.rows().iter().position(|r| r.problem.key == "reboot").unwrap();
        app.sel = i;
        ch(&mut app, 'z');
        assert!(app.rows().iter().all(|r| r.problem.key != "reboot"));
        assert_eq!(app.progress(), (2, 3));
        let s = screen(&app, 100, 30);
        assert!(s.contains("done this round"), "{s}");
        assert!(s.contains("2 of 3"), "{s}");
        // Pressing . and z again brings it back.
        ch(&mut app, '.');
        let i = app.rows().iter().position(|r| r.problem.key == "reboot").unwrap();
        app.sel = i;
        ch(&mut app, 'z');
        ch(&mut app, '.');
        assert!(app.rows().iter().any(|r| r.problem.key == "reboot"));
        assert_eq!(app.progress(), (1, 3));
    }

    #[test]
    fn a_fix_that_didnt_work_says_so() {
        let mut app = test_app();
        app.fixing.insert(("nas".into(), "disk:/".into()));
        app.probed("nas", Ok(FULL_DISK.into()));
        assert!(app.done.is_empty());
        assert!(app.note.as_ref().is_some_and(|(n, _)| n.contains("still there")), "{:?}", app.note);
    }

    #[test]
    fn clicks_pick_rows_machines_and_hints() {
        let mut app = test_app();
        let s = screen(&app, 100, 30);
        // The second problem row.
        let rows = app.rows();
        let title = rows[1].problem.title.clone();
        let (x, y) = find(&s, &title);
        click(&mut app, x, y);
        assert_eq!(app.sel, 1, "clicked {title}");
        // A machine in the strip.
        let (x, y) = find(&s, "web");
        click(&mut app, x, y);
        assert_eq!(app.only(), Some(1));
        // The help hint in the footer.
        let s = screen(&app, 100, 30);
        let (x, y) = find(&s, " ?  help");
        click(&mut app, x + 1, y);
        assert!(matches!(app.popup, Some(Popup::Help)));
        // Any click closes help.
        screen(&app, 100, 30);
        click(&mut app, 0, 0);
        assert!(app.popup.is_none());
    }

    #[test]
    fn a_click_outside_a_popup_closes_it() {
        let mut app = test_app();
        app.popup = Some(Popup::Machine { name: "nas".into(), scroll: 0 });
        let s = screen(&app, 100, 30);
        assert!(s.contains("what rounds checks here"), "{s}");
        click(&mut app, 0, 29);
        assert!(app.popup.is_none());
    }

    #[test]
    fn the_add_form_takes_typing_and_paste() {
        let mut app = test_app();
        ch(&mut app, 'a');
        assert!(matches!(app.popup, Some(Popup::Add(_))));
        app.handle(Msg::Input(Event::Paste("pi@10.0.0.7".into())));
        match &app.popup {
            Some(Popup::Add(f)) => {
                assert_eq!(f.address, "pi@10.0.0.7");
                assert!(!f.name.is_empty(), "a name is suggested");
            }
            other => panic!("{other:?}"),
        }
        let s = screen(&app, 100, 30);
        assert!(s.contains("pi@10.0.0.7"), "{s}");
        press(&mut app, KeyCode::Esc);
        assert!(app.popup.is_none());
    }

    #[test]
    fn everything_clear_says_so() {
        let mut app = test_app();
        for m in &mut app.machines {
            apply(m, Ok("@@end\n".into()), now());
        }
        let s = screen(&app, 100, 30);
        assert!(s.contains("Nothing needs you"), "{s}");
    }

    #[test]
    fn tiny_windows_say_so() {
        let app = test_app();
        assert!(screen(&app, 30, 8).contains("bigger window"));
    }
}
