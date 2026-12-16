//! State and the event loop.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::DefaultTerminal;
use tokio::sync::Semaphore;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use crate::checks::{self, Problem, Report, Severity};
use crate::ignore::Ignored;
use crate::machines::{self, Machine, State};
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
    Details { machine: String, problem: Problem, output: Option<Result<String, String>>, scroll: u16 },
    Confirm { machine: String, problem: Problem },
    Help,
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
        self.pending = Some(Run { machine, command: None });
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
            KeyCode::Char('r') => {
                self.say("Checking every machine again.");
                self.last_round = None;
                self.start_round();
            }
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
        match k.code {
            KeyCode::Enter => self.focus = Focus::Problems,
            KeyCode::Char('s') => match self.only() {
                Some(i) => self.shell(self.machines[i].name.clone()),
                None => self.say("Pick a machine first, then press s for its shell."),
            },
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
            _ => {}
        }
    }

    fn popup_key(&mut self, popup: Popup, k: KeyEvent) {
        match popup {
            Popup::Help => self.popup = None,
            Popup::Confirm { machine, problem } => match k.code {
                // Only a literal y runs a fix; Enter never does.
                KeyCode::Char('y') => {
                    self.popup = None;
                    self.pending = Some(Run { machine, command: problem.fix.map(|f| f.command) });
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
                KeyCode::Down
                | KeyCode::Char('j')
                | KeyCode::PageDown
                | KeyCode::Up
                | KeyCode::Char('k')
                | KeyCode::PageUp => {
                    if let Some(Popup::Details { scroll, .. }) = &mut self.popup {
                        *scroll = match k.code {
                            KeyCode::Down | KeyCode::Char('j') => scroll.saturating_add(1),
                            KeyCode::PageDown => scroll.saturating_add(10),
                            KeyCode::Up | KeyCode::Char('k') => scroll.saturating_sub(1),
                            _ => scroll.saturating_sub(10),
                        };
                    }
                }
                _ => {}
            },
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

/// Hand the terminal to a shell or a fix, then take it back.
fn run_here(terminal: &mut DefaultTerminal, app: &App, run: &Run) -> std::io::Result<Option<i32>> {
    let Some(m) = app.machines.iter().find(|m| m.name == run.machine) else { return Ok(None) };
    ratatui::restore();
    let mut out = std::io::stdout();
    let place = match &m.target {
        Target::Local => "this computer".to_string(),
        Target::Ssh(_) => m.name.clone(),
    };
    match &run.command {
        Some(cmd) => writeln!(out, "\n\x1b[1mrounds\x1b[0m · running on {place}\n\x1b[33m$ {cmd}\x1b[0m\n")?,
        None => writeln!(out, "\n\x1b[1mrounds\x1b[0m · opening a shell on {place}. Exit it to go back.\n")?,
    }
    out.flush()?;
    let status = probe::interactive(&m.target, &app.sock, run.command.as_deref()).status();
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
}
