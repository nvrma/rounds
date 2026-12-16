//! State and the event loop.

use std::cell::RefCell;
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
use crate::ignore::Ignored;
use crate::list::{Address, List};
use crate::machines::{self, Machine, Source, State};
use crate::probe::{self, Failure, Target};

/// A full round of checks this often, while rounds is open.
const ROUND_EVERY: Duration = Duration::from_secs(5 * 60);
/// How many machines are checked at once.
const PARALLEL: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Machines,
    Problems,
}

#[derive(Debug, Clone)]
pub struct Row {
    pub machine: usize,
    pub problem: Problem,
    pub ignored: bool,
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
    /// A row of the machine list: 0 is "all machines".
    Machine(usize),
    /// A problem, by its place in the list.
    Row(usize),
    /// The same as pressing this key.
    Key(KeyCode),
    /// A field of the add form.
    Field(u8),
    /// The rest of a pane, for the scroll wheel.
    Pane(Focus),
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
    pub focus: Focus,
    /// 0 is "all machines", then one per machine.
    pub machine_sel: usize,
    pub sel: usize,
    pub ignored: Ignored,
    pub show_ignored: bool,
    pub popup: Option<Popup>,
    /// A short message in the footer, and when it was set.
    pub note: Option<(String, Instant)>,
    pub discovering: bool,
    pub last_round: Option<Instant>,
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
    // Ignored ones sink to the bottom.
    rows.sort_by(|a, b| a.ignored.cmp(&b.ignored).then(b.problem.severity.cmp(&a.problem.severity)));
    rows
}

impl App {
    pub fn new(tx: UnboundedSender<Msg>, sock: PathBuf) -> Self {
        Self {
            machines: Vec::new(),
            focus: Focus::Problems,
            machine_sel: 0,
            sel: 0,
            ignored: Ignored::load(),
            show_ignored: false,
            popup: None,
            note: None,
            discovering: false,
            last_round: None,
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

    /// Problems that need you (not ignored), on all machines.
    pub fn open_count(&self) -> usize {
        rows_of(&self.machines, None, &self.ignored, false)
            .iter()
            .filter(|r| r.problem.severity > Severity::Info)
            .count()
    }

    pub fn checking(&self) -> usize {
        self.machines.iter().filter(|m| matches!(m.state, State::Checking | State::Waiting)).count()
    }

    /// The last time every machine was checked, as Unix time.
    pub fn checked_at(&self) -> Option<i64> {
        self.machines.iter().filter_map(|m| m.checked_at).min()
    }

    /// Mark an area of the screen as clickable. Called while drawing.
    pub fn hit(&self, area: Rect, act: Act, popup: bool) {
        if area.width > 0 && area.height > 0 {
            self.hits.borrow_mut().push(Hit { area, act, popup });
        }
    }

    fn say(&mut self, s: impl Into<String>) {
        self.note = Some((s.into(), Instant::now()));
    }

    fn find(&self, name: &str) -> Option<usize> {
        self.machines.iter().position(|m| m.name == name)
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

    fn got_machines(&mut self, found: Vec<Machine>) {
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
        for i in 0..self.machines.len() {
            self.probe(i);
        }
    }

    pub fn probe(&mut self, i: usize) {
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
            let result = probe::probe(&target, &sock).await;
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
            Msg::Probed { name, result } => {
                self.keep_selection(|app| {
                    if let Some(i) = app.find(&name) {
                        apply(&mut app.machines[i], result, now());
                    }
                });
            }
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

    fn toggle_ignore(&mut self, row: &Row) {
        let name = self.machines[row.machine].name.clone();
        match self.ignored.toggle(&name, &row.problem.key) {
            Ok(true) => {
                self.say(format!("Ignoring \"{}\" on {name}. Press . to show ignored problems.", row.problem.title))
            }
            Ok(false) => self.say(format!("\"{}\" on {name} shows again.", row.problem.title)),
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

    fn key(&mut self, k: KeyEvent) {
        if k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char('c') {
            self.quit = true;
            return;
        }
        if let Some(popup) = self.popup.clone() {
            self.popup_key(popup, k);
            return;
        }
        match k.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('?') => self.popup = Some(Popup::Help),
            KeyCode::Char('r') => self.check_again(),
            KeyCode::Char('a') => self.popup = Some(Popup::Add(AddForm::default())),
            KeyCode::Tab | KeyCode::BackTab => {
                self.focus = if self.focus == Focus::Machines { Focus::Problems } else { Focus::Machines };
            }
            KeyCode::Left | KeyCode::Char('h') => self.focus = Focus::Machines,
            KeyCode::Right | KeyCode::Char('l') => self.focus = Focus::Problems,
            KeyCode::Char('.') => {
                self.keep_selection(|app| app.show_ignored = !app.show_ignored);
                let s = if self.show_ignored { "Showing ignored problems." } else { "Hiding ignored problems." };
                self.say(s);
            }
            // Back to every machine's problems.
            KeyCode::Esc if self.machine_sel != 0 => {
                self.machine_sel = 0;
                self.sel = 0;
            }
            _ => match self.focus {
                Focus::Machines => self.machines_key(k),
                Focus::Problems => self.problems_key(k),
            },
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

    fn machines_key(&mut self, k: KeyEvent) {
        let len = self.machines.len() + 1;
        if Self::move_by(&mut self.machine_sel, len, k.code) {
            self.sel = 0;
            return;
        }
        match (k.code, self.only()) {
            (KeyCode::Enter, Some(i)) => self.open_machine(i),
            (KeyCode::Enter, None) => self.focus = Focus::Problems,
            (KeyCode::Char('s'), Some(i)) => self.shell(self.machines[i].name.clone()),
            (KeyCode::Char('x'), Some(i)) => self.ask_remove(self.machines[i].name.clone()),
            (KeyCode::Char('s' | 'x'), None) => self.say("Pick a machine first."),
            _ => {}
        }
    }

    fn problems_key(&mut self, k: KeyEvent) {
        let rows = self.rows();
        if Self::move_by(&mut self.sel, rows.len(), k.code) {
            return;
        }
        let Some(row) = rows.get(self.sel).cloned() else { return };
        let name = self.machines[row.machine].name.clone();
        match k.code {
            KeyCode::Enter => self.open_details(&row),
            KeyCode::Char('f') => self.ask_fix(name, row.problem),
            KeyCode::Char('s') => self.shell(name),
            KeyCode::Char('i') => self.toggle_ignore(&row),
            KeyCode::Char('m') => self.open_machine(row.machine),
            _ => {}
        }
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
            Popup::Help => self.popup = None,
            Popup::Confirm { machine, problem } => match k.code {
                // Only a literal y runs a fix; Enter never does.
                KeyCode::Char('y') => {
                    self.popup = None;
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
                self.machine_sel = i + 1;
                self.sel = 0;
                self.focus = Focus::Problems;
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

    /// The pane under the pointer, for the wheel.
    fn pane_at(&self, x: u16, y: u16) -> Option<Focus> {
        let p = Position::new(x, y);
        self.hits.borrow().iter().find_map(|h| match h.act {
            Act::Pane(f) if !h.popup && h.area.contains(p) => Some(f),
            _ => None,
        })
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
                if let Some(f) = self.pane_at(m.column, m.row) {
                    self.focus = f;
                    match f {
                        Focus::Machines => self.machines_key(KeyEvent::from(code)),
                        Focus::Problems => self.problems_key(KeyEvent::from(code)),
                    }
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
                let again = self.focus == Focus::Machines && self.machine_sel == i;
                self.focus = Focus::Machines;
                if self.machine_sel != i {
                    self.machine_sel = i;
                    self.sel = 0;
                }
                if (again || double) && i > 0 {
                    self.open_machine(i - 1);
                }
            }
            Some(Act::Row(i)) => {
                let again = self.focus == Focus::Problems && self.sel == i;
                self.focus = Focus::Problems;
                self.sel = i;
                if (again || double)
                    && let Some(row) = self.selected()
                {
                    self.open_details(&row);
                }
            }
            Some(Act::Key(k)) => self.key(KeyEvent::from(k)),
            Some(Act::Pane(f)) => self.focus = f,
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

pub async fn run(terminal: &mut DefaultTerminal) -> anyhow::Result<()> {
    let sock = probe::runtime_dir()?;
    let (tx, mut rx) = unbounded_channel();
    let paused = Arc::new(AtomicBool::new(false));
    spawn_input(tx.clone(), paused.clone());
    let mut app = App::new(tx, sock);
    app.machines = vec![machines::local()];
    app.start_round();
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    loop {
        app.hits.borrow_mut().clear();
        terminal.draw(|f| crate::ui::draw(f, &app))?;
        tokio::select! {
            Some(msg) = rx.recv() => {
                app.handle(msg);
                // Take everything else that's waiting before drawing again.
                while let Ok(msg) = rx.try_recv() {
                    app.handle(msg);
                }
            }
            _ = tick.tick() => app.tick(),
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
                if run.relogin
                    && let Some(d) = app.machines[i].dest()
                {
                    probe::close(d, &app.sock);
                }
                app.probe(i);
            }
        }
        if app.quit {
            break;
        }
    }
    for m in &app.machines {
        if let Some(d) = m.dest() {
            probe::close(d, &app.sock);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(name: &str) -> Machine {
        Machine::new(name, Target::Ssh(name.into()), "")
    }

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

    fn screen(app: &App, w: u16, h: u16) -> String {
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        app.hits.borrow_mut().clear();
        t.draw(|f| crate::ui::draw(f, app)).unwrap();
        let buf = t.backend().buffer().clone();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>().trim_end().to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn test_app() -> App {
        let (tx, _rx) = unbounded_channel();
        let mut app = App::new(tx, PathBuf::from("/nonexistent"));
        app.ignored = Ignored::at(None);
        let mut a = machine("nas");
        apply(&mut a, Ok("@@disk\n/dev/sda 41152736 39880000 1272736 97% /\n@@end\n".into()), 0);
        let mut b = machine("web");
        apply(&mut b, Ok("@@services\nsvc|failed|x.service|X\n@@reboot\nneeded=yes\n@@end\n".into()), 0);
        app.machines = vec![a, b];
        app
    }

    fn click(app: &mut App, x: u16, y: u16) {
        app.mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        });
        app.last_click = None;
    }

    fn find(text: &str, needle: &str) -> (u16, u16) {
        for (y, line) in text.lines().enumerate() {
            if let Some(b) = line.find(needle) {
                return (line[..b].chars().count() as u16, y as u16);
            }
        }
        panic!("{needle:?} not on screen:\n{text}");
    }

    #[test]
    fn the_screen_groups_problems_by_urgency() {
        let app = test_app();
        let s = screen(&app, 100, 24);
        assert!(s.contains("rounds"), "{s}");
        assert!(s.contains("needs you now"), "{s}");
        assert!(s.contains("machines"), "{s}");
        let (_, now) = find(&s, "needs you now");
        let (_, disk) = find(&s, "nas  ");
        assert!(disk > now, "{s}");
    }

    #[test]
    fn clicks_pick_rows_machines_and_hints() {
        let mut app = test_app();
        let s = screen(&app, 100, 24);
        // The second problem row.
        let rows = app.rows();
        let second = &app.machines[rows[1].machine].name.clone();
        let title = rows[1].problem.title.clone();
        let (x, y) = find(&s, &title);
        click(&mut app, x, y);
        assert_eq!(app.sel, 1, "clicked {second}: {title}");
        // A machine in the list.
        let (x, y) = find(&s, "● web");
        click(&mut app, x + 2, y);
        assert_eq!(app.focus, Focus::Machines);
        assert_eq!(app.only(), Some(1));
        // The help hint in the footer.
        let s = screen(&app, 100, 24);
        let (x, y) = find(&s, " ?  help");
        click(&mut app, x + 1, y);
        assert!(matches!(app.popup, Some(Popup::Help)));
        // Any click closes help.
        screen(&app, 100, 24);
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
        app.key(KeyEvent::from(KeyCode::Char('a')));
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
        app.key(KeyEvent::from(KeyCode::Esc));
        assert!(app.popup.is_none());
    }

    #[test]
    fn tiny_windows_say_so() {
        let app = test_app();
        assert!(screen(&app, 30, 8).contains("bigger window"));
    }
}
