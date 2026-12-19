//! The first run: a welcome, the machines to check, and the first round,
//! live. Three full-screen steps. Esc skips it at any point; `rounds
//! --setup` or `w` in the help card brings it back.

use std::collections::BTreeSet;
use std::path::PathBuf;

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use crate::app::{Act, App};
use crate::machines::{Machine, Source, State};
use crate::theme::*;
use crate::ui::{SPIN, bar, bold, centre, centre_hints, machine_mark, put, rule, wrap};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Welcome,
    Machines,
    FirstRound,
}

/// What this computer already has for rounds, shown on the welcome step.
#[derive(Debug, Clone, Default)]
pub struct Env {
    /// `OpenSSH_9.6p1`.
    pub ssh: Option<String>,
    /// `~/.ssh/id_ed25519`, or `ssh agent`.
    pub key: Option<String>,
    /// Hosts in ~/.ssh/config.
    pub hosts: usize,
    /// None: not installed. Some(false): installed, but rounds is told not to use it.
    pub tailscale: Option<bool>,
}

impl Env {
    pub fn read() -> Self {
        let ssh = std::process::Command::new("ssh")
            .arg("-V")
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(if o.stderr.is_empty() { &o.stdout } else { &o.stderr }).to_string())
            .and_then(|s| s.split([',', ' ']).next().map(str::to_string))
            .filter(|s| !s.is_empty());
        let dir = crate::hosts::ssh_dir();
        let key = ["id_ed25519", "id_ecdsa", "id_rsa"]
            .iter()
            .find(|k| dir.join(k).exists())
            .map(|k| format!("~/.ssh/{k}"))
            .or_else(|| std::env::var_os("SSH_AUTH_SOCK").map(|_| "ssh agent".to_string()));
        let hosts = crate::hosts::scan().hosts.len();
        let installed = std::env::var_os("PATH")
            .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("tailscale").exists()))
            || PathBuf::from("/Applications/Tailscale.app").exists();
        let tailscale = installed.then(crate::tailscale::enabled);
        Self { ssh, key, hosts, tailscale }
    }
}

#[derive(Debug, Clone)]
pub struct Setup {
    pub step: Step,
    /// The machine picked on the machines step.
    pub sel: usize,
    /// Machines you unticked: they're hidden when the first round starts.
    pub skip: BTreeSet<String>,
    /// The machine list is complete (ssh config and Tailscale read).
    pub found: bool,
    pub env: Env,
}

impl Setup {
    pub fn new() -> Self {
        Self::with(Env::read())
    }

    pub fn with(env: Env) -> Self {
        Self { step: Step::Welcome, sel: 0, skip: BTreeSet::new(), found: false, env }
    }
}

fn marker() -> Option<PathBuf> {
    crate::list::config_dir().map(|d| d.join("setup-done"))
}

/// Show setup on this run: it hasn't been done or skipped yet.
pub fn should_show() -> bool {
    if std::env::var_os("ROUNDS_NO_SETUP").is_some_and(|v| !v.is_empty()) {
        return false;
    }
    marker().is_some_and(|m| !m.exists())
}

pub fn mark_done() {
    if let Some(m) = marker() {
        if let Some(d) = m.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(m, format!("{}\n", crate::app::now()));
    }
}

// -------------------------------------------------------------- wordmark

/// `rounds` in block letters: each glyph is 4 pixels wide and 6 tall, drawn
/// with half blocks so it takes 3 rows.
const GLYPHS: [[&str; 6]; 6] = [
    ["....", "....", "#.##", "##..", "#...", "#..."],
    ["....", "....", ".##.", "#..#", "#..#", ".##."],
    ["....", "....", "#..#", "#..#", "#..#", ".###"],
    ["....", "....", "###.", "#..#", "#..#", "#..#"],
    ["...#", "...#", ".###", "#..#", "#..#", ".###"],
    ["....", "....", ".###", "##..", "..##", "###."],
];

pub fn wordmark() -> [Line<'static>; 3] {
    let row = |r: usize| {
        let mut spans = Vec::new();
        for (i, g) in GLYPHS.iter().enumerate() {
            if i > 0 {
                spans.push(Span::raw(" "));
            }
            let s: String = (0..4)
                .map(|x| {
                    let top = g[r * 2].as_bytes()[x] == b'#';
                    let low = g[r * 2 + 1].as_bytes()[x] == b'#';
                    match (top, low) {
                        (true, true) => '█',
                        (true, false) => '▀',
                        (false, true) => '▄',
                        _ => ' ',
                    }
                })
                .collect();
            // The o is the round.
            let style = if i == 1 { bold(st(OK)) } else { bold(st(TEXT)) };
            spans.push(Span::styled(s, style));
        }
        Line::from(spans)
    };
    [row(0), row(1), row(2)]
}

// ------------------------------------------------------------------ draw

fn stepper(step: Step) -> Line<'static> {
    let steps = [(Step::Welcome, "welcome"), (Step::Machines, "your machines"), (Step::FirstRound, "first round")];
    let at = steps.iter().position(|(s, _)| *s == step).unwrap_or(0);
    let mut spans = Vec::new();
    for (i, (_, name)) in steps.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled(" ── ", faint()));
        }
        let (mark, style) = if i < at {
            ("✓".to_string(), st(OK))
        } else {
            (["①", "②", "③"][i].to_string(), if i == at { bold(st(LIVE)) } else { faint() })
        };
        spans.push(Span::styled(format!("{mark} {name}"), style));
    }
    Line::from(spans)
}

pub fn draw(f: &mut Frame, app: &App, setup: &Setup) {
    let area = f.area();
    let buf = f.buffer_mut();
    put(
        buf,
        area.x,
        area.y,
        Line::from(vec![Span::styled(" ◉ ", bold(st(OK))), Span::styled("rounds", bold(st(TEXT)))]),
        12,
    );
    let s = stepper(setup.step);
    let sw = s.width() as u16;
    if sw + 14 <= area.width {
        put(buf, area.right() - sw - 1, area.y, s, sw);
    }
    rule(buf, area.x, area.y + 1, area.width, faint());
    let body = Rect::new(area.x + 2, area.y + 3, area.width.saturating_sub(4), area.height.saturating_sub(5));
    let footer = area.bottom() - 1;
    match setup.step {
        Step::Welcome => welcome(buf, app, setup, body, footer),
        Step::Machines => machines(buf, app, setup, body, footer),
        Step::FirstRound => first_round(buf, app, body, footer),
    }
}

/// A block of lines centred in `area`, left-aligned to each other.
fn block(buf: &mut Buffer, area: Rect, top: u16, lines: &[Line<'static>]) -> u16 {
    let w = lines.iter().map(|l| l.width() as u16).max().unwrap_or(0).min(area.width);
    let x = area.x + (area.width - w) / 2;
    for (i, l) in lines.iter().enumerate() {
        let y = top + i as u16;
        if y >= area.bottom() {
            break;
        }
        put(buf, x, y, l.clone(), w);
    }
    lines.len() as u16
}

fn welcome(buf: &mut Buffer, app: &App, setup: &Setup, body: Rect, footer: u16) {
    let e = &setup.env;
    let ok = |good: bool| if good { Span::styled("✓ ", st(OK)) } else { Span::styled("! ", bold(st(WARN))) };
    let row = |mark: Span<'static>, what: &str, text: String, style: Style| {
        Line::from(vec![mark, Span::styled(format!("{what:<12}"), st(TEXT)), Span::styled(text, style)])
    };
    let mut env = vec![Line::styled("on this computer", bold(st(SECONDARY)))];
    env.push(match &e.ssh {
        Some(v) => row(ok(true), "ssh", v.clone(), st(SECONDARY)),
        None => row(ok(false), "ssh", "not found: rounds needs the ssh command".into(), st(WARN)),
    });
    env.push(match &e.key {
        Some(k) => row(ok(true), "key", k.clone(), st(SECONDARY)),
        None => row(ok(false), "key", "none yet: rounds can set one up for a machine".into(), st(WARN)),
    });
    env.push(row(
        ok(e.hosts > 0),
        "ssh config",
        match e.hosts {
            0 => "no Host entries yet: you can add machines here".into(),
            1 => "1 machine in ~/.ssh/config".into(),
            n => format!("{n} machines in ~/.ssh/config"),
        },
        if e.hosts > 0 { st(SECONDARY) } else { st(WARN) },
    ));
    env.push(match e.tailscale {
        Some(true) => row(ok(true), "tailscale", "your tailnet's machines are listed too".into(), st(SECONDARY)),
        Some(false) => row(Span::styled("– ", faint()), "tailscale", "turned off for rounds".into(), faint()),
        None => row(Span::styled("– ", faint()), "tailscale", "not installed (that's fine)".into(), faint()),
    });

    let mut lines: Vec<Line<'static>> = wordmark().to_vec();
    lines.push(Line::default());
    lines.push(Line::styled("What needs you, across every machine you run.", bold(st(TEXT))));
    lines.push(Line::styled("One queue, checked in rounds, cleared one problem at a time.", st(SECONDARY)));
    lines.push(Line::default());
    let checks = "disk · updates · reboots · services · containers · certificates";
    if body.width as usize >= checks.len() + 20 {
        lines.push(Line::from(vec![Span::styled("each round checks  ", faint()), Span::styled(checks, st(TEXT))]));
    } else {
        lines.push(Line::styled("each round checks", faint()));
        lines.push(Line::styled(checks, st(TEXT)));
    }
    lines.push(Line::default());
    let tall = body.height >= lines.len() as u16 + env.len() as u16 + 4;
    if tall {
        lines.extend(env);
        lines.push(Line::default());
    }
    let promise = "Read-only: a short script over your own ssh. Nothing is installed, and nothing changes until you press f and then y.";
    for l in wrap(promise, 68.min(body.width as usize)) {
        lines.push(Line::styled(l, faint()));
    }
    let top = body.y + body.height.saturating_sub(lines.len() as u16) / 2;
    // The wordmark and the two lines under it are centred; the rest lines up.
    for (i, l) in lines.iter().take(6).enumerate() {
        centre(buf, body, top + i as u16, l.clone());
    }
    block(buf, body, top + 6, &lines[6..]);
    centre_hints(buf, app, body, footer, &[("enter", "let's go"), ("esc", "skip setup"), ("q", "quit")]);
}

fn kind(m: &Machine) -> &'static str {
    match m.source {
        Source::Local => "this computer",
        Source::Config(_) => "ssh config",
        Source::Tailnet => "tailscale",
        Source::Added(_) => "added",
    }
}

fn machines(buf: &mut Buffer, app: &App, setup: &Setup, body: Rect, footer: u16) {
    let ms = &app.machines;
    let count = |k: &str| ms.iter().filter(|m| kind(m) == k).count();
    let w = body.width.min(84);
    let area = Rect::new(body.x + (body.width - w) / 2, body.y, w, body.height);
    put(buf, area.x, area.y, Line::styled("Which machines should rounds check?", bold(st(TEXT))), w);
    let mut found = vec![];
    for (k, words) in [
        ("this computer", "this computer"),
        ("ssh config", "from ~/.ssh/config"),
        ("tailscale", "on Tailscale"),
        ("added", "added by you"),
    ] {
        let n = count(k);
        if n > 0 {
            found.push(if k == "this computer" { words.to_string() } else { format!("{n} {words}") });
        }
    }
    let sub = format!("Found {}.", found.join(", "));
    put(buf, area.x, area.y + 1, Line::styled(sub, st(SECONDARY)), w);
    put(
        buf,
        area.x,
        area.y + 2,
        Line::styled("Untick any you don't want; rounds unhide <name> brings one back.", faint()),
        w,
    );
    let list = Rect::new(area.x, area.y + 4, w, area.height.saturating_sub(6));
    let name_w = ms.iter().map(|m| m.name.chars().count()).max().unwrap_or(0).clamp(6, 18);
    let visible = list.height as usize;
    let offset = setup.sel.saturating_sub(visible.saturating_sub(1));
    for (row, (i, m)) in ms.iter().enumerate().skip(offset).take(visible).enumerate() {
        let y = list.y + row as u16;
        let on = !setup.skip.contains(&m.name);
        let picked = i == setup.sel;
        let r = Rect::new(list.x, y, w, 1);
        if picked {
            for x in r.x..r.right() {
                buf[(x, y)].set_bg(ROW_SEL);
            }
        }
        let note_w = (w as usize).saturating_sub(name_w + 26);
        let note: String = m.note.chars().take(note_w).collect();
        put(
            buf,
            r.x,
            y,
            Line::from(vec![
                Span::styled(if picked { "▌" } else { " " }, st(LIVE)),
                Span::styled(if on { " [✓] " } else { " [ ] " }, if on { bold(st(OK)) } else { faint() }),
                machine_mark(m),
                Span::raw(" "),
                Span::styled(format!("{:<name_w$}", m.name), if on { bold(st(tab_for(&m.name))) } else { faint() }),
                Span::raw("  "),
                Span::styled(format!("{note:<note_w$}"), if on { st(SECONDARY) } else { faint() }),
                Span::styled(format!("  {:>13}", kind(m)), faint()),
            ]),
            w,
        );
        app.hit(r, Act::Pick(i), false);
    }
    let after = list.y + (ms.len().saturating_sub(offset)).min(visible) as u16;
    if !setup.found && after < list.bottom() {
        let s = SPIN[app.frame() % SPIN.len()];
        put(buf, list.x + 2, after, Line::styled(format!("{s} looking in ~/.ssh/config and Tailscale"), meta()), w);
    } else if ms.len() <= 1 && after + 1 < list.bottom() {
        put(
            buf,
            list.x + 2,
            after + 1,
            Line::styled("Only this computer so far. Press a to add a machine by its ssh address.", st(SECONDARY)),
            w,
        );
    }
    let picked = ms.len() - setup.skip.iter().filter(|s| ms.iter().any(|m| &m.name == *s)).count();
    let go = format!("check {picked}");
    centre_hints(
        buf,
        app,
        body,
        footer,
        &[("space", "tick"), ("a", "add a machine"), ("enter", &go), ("←", "back"), ("esc", "skip")],
    );
}

fn status(m: &Machine, app: &App) -> (Span<'static>, Span<'static>) {
    let spin = SPIN[app.frame() % SPIN.len()];
    match &m.state {
        State::Waiting => (Span::styled("◌", faint()), Span::styled("waiting", faint())),
        State::Checking => (Span::styled(spin, st(LIVE)), Span::styled("checking", meta())),
        State::Offline(t) => (Span::styled("○", faint()), Span::styled(format!("offline · {t}"), faint())),
        State::Failed(f) => (
            Span::styled("✗", bold(st(if f.serious { ERR } else { WARN }))),
            Span::styled(f.title.clone(), st(if f.serious { ERR } else { WARN })),
        ),
        State::Checked => {
            let n = m
                .problems
                .iter()
                .filter(|p| p.severity > crate::checks::Severity::Info && !app.ignored.contains(&m.name, &p.key))
                .count();
            if n == 0 {
                (Span::styled("✓", st(OK)), Span::styled("all good", st(OK)))
            } else {
                (
                    Span::styled("●", bold(st(WARN))),
                    Span::styled(format!("{n} need{} you", if n == 1 { "s" } else { "" }), bold(st(WARN))),
                )
            }
        }
    }
}

fn first_round(buf: &mut Buffer, app: &App, body: Rect, footer: u16) {
    let ms = &app.machines;
    let n = ms.len();
    let left = app.checking();
    let w = body.width.min(76);
    let area = Rect::new(body.x + (body.width - w) / 2, body.y, w, body.height);
    let (a, b) = bar(n - left, n, 24);
    let head = if left > 0 { "First round" } else { "First round done" };
    put(buf, area.x, area.y, Line::styled(head, bold(st(TEXT))), w);
    put(
        buf,
        area.x,
        area.y + 1,
        Line::from(vec![
            Span::styled(a, st(OK)),
            Span::styled(b, faint()),
            Span::styled(format!("  {} of {n} checked", n - left), st(SECONDARY)),
        ]),
        w,
    );
    let name_w = ms.iter().map(|m| m.name.chars().count()).max().unwrap_or(0).clamp(6, 18);
    let keys: Vec<Line<'static>> = [
        ("↑ ↓", "pick a problem: it opens with its fix"),
        ("f", "fix it: the exact command, run only after y"),
        ("z  i", "later (back tomorrow) or ignore for good"),
        ("tab", "one machine at a time"),
    ]
    .iter()
    .map(|(k, l)| Line::from(vec![Span::styled(format!("  {k:<6}"), bold(st(LIVE))), Span::styled(*l, st(TEXT))]))
    .collect();
    let room = area.height.saturating_sub(3);
    let tips = if left == 0 && room as usize >= n.min(8) + keys.len() + 4 { keys.len() as u16 + 3 } else { 0 };
    let list_h = room.saturating_sub(tips) as usize;
    for (i, m) in ms.iter().take(list_h).enumerate() {
        let (mark, text) = status(m, app);
        let mark = if m.state == State::Checked { machine_mark(m) } else { mark };
        let calm = m
            .problems
            .iter()
            .all(|p| p.severity == crate::checks::Severity::Info || app.ignored.contains(&m.name, &p.key));
        let mark = if mark.content == "●" && calm { Span::styled("✓", st(OK)) } else { mark };
        let y = area.y + 3 + i as u16;
        put(
            buf,
            area.x,
            y,
            Line::from(vec![
                Span::raw("  "),
                mark,
                Span::raw("  "),
                Span::styled(format!("{:<name_w$}", m.name), st(tab_for(&m.name))),
                Span::raw("  "),
                text,
            ]),
            w,
        );
    }
    if ms.len() > list_h && list_h > 0 {
        put(
            buf,
            area.x + 2,
            area.y + 3 + list_h as u16 - 1,
            Line::styled(format!("… and {} more", ms.len() - list_h + 1), faint()),
            w,
        );
    }
    if tips > 0 {
        let y = area.y + 3 + n.min(list_h) as u16 + 1;
        let open = app.open_count();
        let on = ms
            .iter()
            .filter(|m| {
                m.state_problem()
                    .into_iter()
                    .chain(m.problems.iter().cloned())
                    .any(|p| p.severity > crate::checks::Severity::Info && !app.ignored.contains(&m.name, &p.key))
            })
            .count();
        let verdict = match open {
            0 => Line::styled("Nothing needs you. rounds checks again every 5 minutes while it's open.", bold(st(OK))),
            1 => Line::styled("1 thing needs you. Here's how you clear it:", bold(st(TEXT))),
            k => Line::styled(
                format!("{k} things need you, on {on} machines. Here's how you clear them:"),
                bold(st(TEXT)),
            ),
        };
        put(buf, area.x, y, verdict, w);
        for (i, l) in keys.into_iter().enumerate() {
            put(buf, area.x, y + 2 + i as u16, l, w);
        }
    }
    let go = if left > 0 { "start now" } else { "start" };
    centre_hints(buf, app, body, footer, &[("enter", go), ("esc", "skip")]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{FULL_DISK, click, find, press, screen, test_app};
    use crate::app::{Popup, apply};
    use crossterm::event::KeyCode;

    fn env() -> Env {
        Env { ssh: Some("OpenSSH_9.6p1".into()), key: Some("~/.ssh/id_ed25519".into()), hosts: 3, tailscale: None }
    }

    fn setup_app() -> App {
        let mut app = test_app();
        for m in &mut app.machines {
            m.state = State::Waiting;
            m.problems.clear();
            m.checked_at = None;
        }
        app.setup = Some(Setup::with(env()));
        app
    }

    #[test]
    fn the_wordmark_is_three_rows_of_half_blocks() {
        let rows = wordmark();
        assert!(rows.iter().all(|r| r.width() == 6 * 4 + 5));
        let text: String = rows.iter().map(|r| r.to_string()).collect();
        assert!(text.contains('█') && text.contains('▀') && text.contains('▄'));
    }

    #[test]
    fn welcome_shows_the_pitch_and_this_computer() {
        let app = setup_app();
        let s = screen(&app, 100, 32);
        assert!(s.contains("① welcome"), "{s}");
        assert!(s.contains("What needs you"), "{s}");
        assert!(s.contains("OpenSSH_9.6p1"), "{s}");
        assert!(s.contains("3 machines in ~/.ssh/config"), "{s}");
        assert!(s.contains("let's go"), "{s}");
    }

    #[test]
    fn nothing_is_checked_until_you_pick_machines() {
        let mut app = setup_app();
        app.probe(0);
        assert_eq!(app.machines[0].state, State::Waiting, "setup holds the checks");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.setup.as_ref().unwrap().step, Step::Machines);
        let s = screen(&app, 100, 30);
        assert!(s.contains("Which machines should rounds check?"), "{s}");
        assert!(s.contains("[✓]"), "{s}");
        // Untick web with space; click it to tick it again, then again off.
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Char(' '));
        assert!(app.setup.as_ref().unwrap().skip.contains("web"));
        let s = screen(&app, 100, 30);
        assert!(s.contains("check 1"), "{s}");
        let (x, y) = find(&s, "web");
        click(&mut app, x, y);
        assert!(app.setup.as_ref().unwrap().skip.is_empty());
        press(&mut app, KeyCode::Left);
        assert_eq!(app.setup.as_ref().unwrap().step, Step::Welcome);
    }

    #[test]
    fn the_first_round_shows_each_machine_then_how_to_clear_it() {
        let mut app = setup_app();
        app.setup.as_mut().unwrap().step = Step::FirstRound;
        app.machines[0].state = State::Checking;
        let s = screen(&app, 100, 30);
        assert!(s.contains("First round"), "{s}");
        assert!(s.contains("checking"), "{s}");
        apply(&mut app.machines[0], Ok(FULL_DISK.into()), 0);
        apply(&mut app.machines[1], Ok("@@end\n".into()), 0);
        let s = screen(&app, 100, 30);
        assert!(s.contains("First round done"), "{s}");
        assert!(s.contains("1 needs you"), "{s}");
        assert!(s.contains("all good"), "{s}");
        assert!(s.contains("Here's how you clear it"), "{s}");
    }

    #[test]
    fn esc_skips_setup_and_help_brings_it_back() {
        let mut app = setup_app();
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: tests that read XDG_CONFIG_HOME don't run alongside this one.
        unsafe { std::env::set_var("XDG_CONFIG_HOME", dir.path()) };
        for m in &mut app.machines {
            apply(m, Ok("@@end\n".into()), 0);
        }
        press(&mut app, KeyCode::Esc);
        assert!(app.setup.is_none());
        assert!(dir.path().join("rounds/setup-done").exists());
        assert!(!should_show());
        app.popup = Some(Popup::Help);
        press(&mut app, KeyCode::Char('w'));
        assert!(app.setup.is_some());
    }
}
