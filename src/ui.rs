//! Drawing. Nothing here changes state.

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph, Widget, Wrap};

use crate::app::{App, Focus, Popup, Row, now};
use crate::checks::{Problem, Severity, span};
use crate::machines::{Machine, State};
use crate::theme::*;

const MIN_W: u16 = 50;
const MIN_H: u16 = 12;
const MACHINES_W: u16 = 28;

fn bold(s: Style) -> Style {
    s.add_modifier(Modifier::BOLD)
}

/// Draw `line` at (x, y), cut to `w` columns.
fn put(buf: &mut Buffer, x: u16, y: u16, line: Line, w: u16) {
    buf.set_line(x, y, &line, w);
}

/// A pane: hairline border; the focused one gets a heavy top rule.
fn frame(buf: &mut Buffer, area: Rect, focused: bool, title: &str, right: Vec<Span>) -> Rect {
    let block = Block::bordered().border_style(st(RULE));
    let inner = block.inner(area);
    block.render(area, buf);
    if focused {
        for x in area.left()..area.right() {
            let sym = if x == area.left() {
                "┍"
            } else if x == area.right() - 1 {
                "┑"
            } else {
                "━"
            };
            buf[(x, area.y)].set_symbol(sym).set_fg(FOCUS_RULE);
        }
    }
    let t = if focused { bold(st(TEXT)) } else { st(SECONDARY) };
    put(buf, area.x + 2, area.y, Line::styled(format!(" {} ", tracked(title)), t), area.width.saturating_sub(4));
    if !right.is_empty() {
        let mut r = vec![Span::raw(" ")];
        r.extend(right);
        r.push(Span::raw(" "));
        let line = Line::from(r);
        let w = line.width() as u16;
        let title_w = tracked(title).chars().count() as u16 + 4;
        if w + title_w + 6 < area.width {
            put(buf, area.right() - 2 - w, area.y, line, w);
        }
    }
    inner
}

fn hints(pairs: &[(&str, &str)]) -> Line<'static> {
    let mut spans = Vec::new();
    for (i, (k, l)) in pairs.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw("   "));
        }
        spans.push(Span::styled(k.to_string(), bold(st(LIVE))));
        spans.push(Span::styled(format!(" {l}"), st(SECONDARY)));
    }
    Line::from(spans)
}

/// Only the hints that fit, dropping from the end.
fn fitting_hints(pairs: &[(&str, &str)], w: u16) -> Line<'static> {
    let mut n = pairs.len();
    while n > 0 {
        let line = hints(&pairs[..n]);
        if line.width() as u16 <= w {
            return line;
        }
        n -= 1;
    }
    Line::default()
}

fn ago(at: i64) -> String {
    let s = now() - at;
    if s < 60 { "just now".into() } else { format!("{} ago", span(s)) }
}

// --------------------------------------------------------------------- draw

pub fn draw(f: &mut Frame, app: &App) {
    let area = f.area();
    if area.width < MIN_W || area.height < MIN_H {
        let msg = Paragraph::new(vec![
            Line::styled("rounds needs a bigger window", bold(st(TEXT))),
            Line::styled(format!("at least {MIN_W} × {MIN_H}"), st(SECONDARY)),
        ])
        .alignment(Alignment::Center);
        let y = area.y + (area.height / 2).saturating_sub(1);
        f.render_widget(msg, Rect::new(area.x, y, area.width, 2.min(area.height)));
        return;
    }
    let header = Rect::new(area.x, area.y, area.width, 1);
    let footer = Rect::new(area.x, area.bottom() - 1, area.width, 1);
    let body = Rect::new(area.x, area.y + 1, area.width, area.height - 2);
    let mw = MACHINES_W.min(body.width / 3);
    let left = Rect::new(body.x, body.y, mw, body.height);
    let right = Rect::new(body.x + mw, body.y, body.width - mw, body.height);

    let buf = f.buffer_mut();
    draw_header(buf, app, header);
    draw_machines(buf, app, left);
    draw_problems(buf, app, right);
    draw_footer(buf, app, footer);

    match &app.popup {
        Some(Popup::Help) => draw_help(f, area),
        Some(Popup::Details { machine, problem, output, scroll }) => {
            draw_details(f, app, area, machine, problem, output.as_ref(), *scroll)
        }
        Some(Popup::Confirm { machine, problem }) => draw_confirm(f, area, machine, problem),
        None => {}
    }
}

fn draw_header(buf: &mut Buffer, app: &App, area: Rect) {
    let mut spans = vec![Span::styled(" rounds ", bold(st(TEXT))), Span::styled("· ", faint())];
    let open = app.open_count();
    let critical = app.rows().iter().filter(|r| !r.ignored && r.problem.severity == Severity::Critical).count();
    let n = app.machines.len();
    let machines = format!("{n} machine{}", if n == 1 { "" } else { "s" });
    if open == 0 {
        spans.push(Span::styled("nothing needs you", st(OK)));
    } else {
        spans.push(Span::styled(format!("{open} need{} you", if open == 1 { "s" } else { "" }), bold(st(WARN))));
        if critical > 0 {
            spans.push(Span::styled(" · ", faint()));
            spans.push(Span::styled(format!("{critical} now"), bold(st(ERR))));
        }
    }
    spans.push(Span::styled(format!(" · {machines}"), st(SECONDARY)));
    let checking = app.checking();
    let right = if app.discovering && n <= 1 {
        "finding machines…".to_string()
    } else if checking > 0 {
        format!("checking {checking} of {n}…")
    } else if let Some(at) = app.checked_at() {
        format!("checked {}", ago(at))
    } else {
        String::new()
    };
    put(buf, area.x, area.y, Line::from(spans), area.width);
    let r = Line::styled(format!("{right} "), meta());
    let w = r.width() as u16;
    if w + 40 < area.width {
        put(buf, area.right() - w, area.y, r, w);
    }
}

/// The mark in front of a machine: how it is, at a glance.
fn machine_mark(m: &Machine) -> Span<'static> {
    let worst = m.problems.iter().map(|p| p.severity).max();
    match &m.state {
        State::Waiting | State::Checking if m.checked_at.is_none() => Span::styled("◌", faint()),
        State::Failed(f) if f.serious => Span::styled("✗", bold(st(ERR))),
        State::Failed(_) => Span::styled("!", bold(st(WARN))),
        State::Offline(_) => Span::styled("–", faint()),
        _ => match worst {
            Some(Severity::Critical) => Span::styled("✗", bold(st(ERR))),
            Some(Severity::Warning) => Span::styled("!", bold(st(WARN))),
            _ => Span::styled("●", st(OK)),
        },
    }
}

fn draw_machines(buf: &mut Buffer, app: &App, area: Rect) {
    let focused = app.focus == Focus::Machines;
    let inner = frame(buf, area, focused, "machines", vec![]);
    let w = inner.width;
    let mut lines: Vec<(Line, bool)> = Vec::new();
    let total = app.open_count();
    let all = Line::from(vec![
        Span::styled("  All machines", bold(st(TEXT))),
        Span::raw(" "),
        Span::styled(if total > 0 { total.to_string() } else { String::new() }, st(WARN)),
    ]);
    lines.push((all, app.machine_sel == 0));
    for (i, m) in app.machines.iter().enumerate() {
        let open = m
            .state_problem()
            .into_iter()
            .chain(m.problems.iter().cloned())
            .filter(|p| p.severity > Severity::Info && !app.ignored.contains(&m.name, &p.key))
            .count();
        let checking = matches!(m.state, State::Checking) && m.checked_at.is_some();
        let count = if open > 0 { open.to_string() } else { String::new() };
        let name_w = (w as usize).saturating_sub(6 + count.len());
        let name: String = m.name.chars().take(name_w).collect();
        let pad = name_w.saturating_sub(name.chars().count());
        let line = Line::from(vec![
            Span::raw(" "),
            machine_mark(m),
            Span::raw(" "),
            Span::styled(name, st(tab_for(&m.name))),
            Span::raw(" ".repeat(pad)),
            Span::styled(if checking { "…" } else { " " }, faint()),
            Span::styled(count, bold(st(WARN))),
        ]);
        lines.push((line, app.machine_sel == i + 1));
    }
    let visible = inner.height as usize;
    let offset = app.machine_sel.saturating_sub(visible.saturating_sub(1));
    for (row, (line, selected)) in lines.into_iter().skip(offset).take(visible).enumerate() {
        let r = Rect::new(inner.x, inner.y + row as u16, w, 1);
        let style = if selected { Style::new().bg(ROW_SEL) } else { Style::new() };
        Paragraph::new(line).style(style).render(r, buf);
    }
    // What the selected machine is, under the list when there's room.
    if let Some(m) = app.only().and_then(|i| app.machines.get(i)) {
        let mut about = vec![Line::styled(m.note.clone(), meta())];
        if let Some(sys) = &m.system {
            about.push(Line::styled(sys.name().to_string(), faint()));
            if let Some(up) = sys.uptime() {
                about.push(Line::styled(format!("up {up}"), faint()));
            }
        }
        if let Some(at) = m.checked_at {
            about.push(Line::styled(format!("checked {}", ago(at)), faint()));
        }
        let used = (app.machines.len() + 1 - offset).min(visible) as u16;
        let h = about.len() as u16;
        if used + h + 1 < inner.height {
            let r = Rect::new(inner.x + 1, inner.bottom() - h, w.saturating_sub(1), h);
            Paragraph::new(about).render(r, buf);
        }
    }
}

fn row_lines(app: &App, row: &Row, w: u16, name_w: usize) -> [Line<'static>; 2] {
    let m = &app.machines[row.machine];
    let p = &row.problem;
    let sev = if row.ignored { faint() } else { severity(p.severity) };
    let title = if row.ignored { faint() } else { st(TEXT) };
    let mut first = vec![
        Span::raw(" "),
        Span::styled(glyph(p.severity), sev),
        Span::raw(" "),
        Span::styled(format!("{:<name_w$}", m.name), st(tab_for(&m.name))),
        Span::raw("  "),
        Span::styled(p.title.clone(), title),
    ];
    if row.ignored {
        first.push(Span::styled("  ignored", meta()));
    }
    let mut detail = p.detail.clone();
    if p.fix.is_some() {
        detail = if detail.is_empty() { "f fixes it".into() } else { format!("{detail} · f fixes it") };
    }
    let max = (w as usize).saturating_sub(4);
    if detail.chars().count() > max {
        detail = detail.chars().take(max.saturating_sub(1)).collect::<String>() + "…";
    }
    [Line::from(first), Line::from(vec![Span::raw("   "), Span::styled(detail, faint())])]
}

fn draw_problems(buf: &mut Buffer, app: &App, area: Rect) {
    let focused = app.focus == Focus::Problems;
    let rows = app.rows();
    let right = if app.ignored.len() > 0 && !app.show_ignored {
        vec![Span::styled(format!("{} ignored", app.ignored.len()), meta())]
    } else {
        vec![]
    };
    let inner = frame(buf, area, focused, "needs you", right);
    if rows.is_empty() {
        return draw_empty(buf, app, inner);
    }
    let visible = (inner.height / 2).max(1) as usize;
    let sel = app.sel.min(rows.len() - 1);
    let offset = sel.saturating_sub(visible - 1);
    let name_w = rows.iter().map(|r| app.machines[r.machine].name.chars().count()).max().unwrap_or(0).min(20);
    for (n, row) in rows.iter().enumerate().skip(offset).take(visible) {
        let y = inner.y + ((n - offset) * 2) as u16;
        let r = Rect::new(inner.x, y, inner.width, 2.min(inner.bottom() - y));
        let style = if n == sel && focused { Style::new().bg(ROW_SEL) } else { Style::new() };
        Paragraph::new(row_lines(app, row, inner.width, name_w).to_vec()).style(style).render(r, buf);
    }
    if rows.len() > visible {
        let more = Line::styled(format!(" {} of {} ", sel + 1, rows.len()), meta());
        let w = more.width() as u16;
        put(buf, area.right() - 2 - w, area.bottom() - 1, more, w);
    }
}

fn draw_empty(buf: &mut Buffer, app: &App, inner: Rect) {
    let checking = app.checking();
    let lines = if app.machines.is_empty() || (checking > 0 && app.checked_at().is_none()) {
        vec![
            Line::styled("Checking your machines…", bold(st(TEXT))),
            Line::styled("disk · updates · reboot · services · containers · certificates", faint()),
        ]
    } else {
        let what = match app.only().and_then(|i| app.machines.get(i)) {
            Some(m) => format!("{} looks fine.", m.name),
            None => "Nothing needs you.".into(),
        };
        let mut l = vec![
            Line::styled(format!("✓ {what}"), bold(st(OK))),
            Line::styled("Disk, updates, reboots, services, containers and certificates are all fine.", faint()),
        ];
        if app.machines.len() <= 1 && !app.discovering {
            l.push(Line::default());
            l.push(Line::styled("Only this computer is listed. Add machines to ~/.ssh/config", st(SECONDARY)));
            l.push(Line::styled("or join Tailscale, and rounds finds them by itself.", st(SECONDARY)));
        }
        l
    };
    let h = lines.len() as u16;
    let y = inner.y + inner.height.saturating_sub(h) / 2;
    Paragraph::new(lines)
        .alignment(Alignment::Center)
        .wrap(Wrap { trim: true })
        .render(Rect::new(inner.x + 1, y, inner.width.saturating_sub(2), h.min(inner.height)), buf);
}

fn draw_footer(buf: &mut Buffer, app: &App, area: Rect) {
    if let Some((note, _)) = &app.note {
        put(buf, area.x + 1, area.y, Line::styled(note.clone(), st(TEXT)), area.width - 1);
        return;
    }
    let pairs: &[(&str, &str)] = match app.focus {
        Focus::Problems if !app.rows().is_empty() => &[
            ("enter", "details"),
            ("f", "fix"),
            ("s", "shell"),
            ("i", "ignore"),
            ("r", "check again"),
            ("?", "keys"),
            ("q", "quit"),
        ],
        Focus::Machines => {
            &[("j/k", "pick"), ("s", "shell"), ("tab", "problems"), ("r", "check again"), ("?", "keys"), ("q", "quit")]
        }
        _ => &[("r", "check again"), ("tab", "machines"), ("?", "keys"), ("q", "quit")],
    };
    put(buf, area.x + 1, area.y, fitting_hints(pairs, area.width - 1), area.width - 1);
}

// ------------------------------------------------------------------- popups

fn card(f: &mut Frame, area: Rect, w: u16, h: u16, title: &str) -> Rect {
    let w = w.min(area.width.saturating_sub(4));
    let h = h.min(area.height.saturating_sub(2));
    let r = Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h);
    f.render_widget(Clear, r);
    let buf = f.buffer_mut();
    let inner = frame(buf, r, true, title, vec![]);
    Rect::new(inner.x + 1, inner.y + 1, inner.width.saturating_sub(2), inner.height.saturating_sub(2))
}

fn draw_details(
    f: &mut Frame,
    app: &App,
    area: Rect,
    machine: &str,
    p: &Problem,
    output: Option<&Result<String, String>>,
    scroll: u16,
) {
    let mut lines = vec![
        Line::from(vec![
            Span::styled(glyph(p.severity), severity(p.severity)),
            Span::raw(" "),
            Span::styled(p.title.clone(), bold(st(TEXT))),
        ]),
        Line::from(vec![
            Span::styled(machine.to_string(), st(tab_for(machine))),
            Span::styled(format!(" · {} · {}", p.check.label(), p.severity.word()), meta()),
        ]),
    ];
    if !p.detail.is_empty() {
        lines.push(Line::styled(p.detail.clone(), st(SECONDARY)));
    }
    if !p.explain.is_empty() {
        lines.push(Line::default());
        lines.push(Line::styled(p.explain.clone(), st(TEXT)));
    }
    if let Some(fix) = &p.fix {
        lines.push(Line::default());
        lines.push(Line::styled("THE FIX", bold(st(SECONDARY))));
        lines.push(Line::styled(fix.what.clone(), st(TEXT)));
        lines.push(Line::styled(format!("$ {}", fix.command), st(LIVE)));
    }
    if p.look.is_some() {
        lines.push(Line::default());
        lines.push(Line::styled("WHAT ROUNDS SEES", bold(st(SECONDARY))));
        match output {
            None => lines.push(Line::styled("Looking…", meta())),
            Some(Ok(out)) => lines.extend(out.lines().map(|l| Line::styled(l.replace('\t', "    "), faint()))),
            Some(Err(e)) => lines.push(Line::styled(e.clone(), st(ERR))),
        }
    }
    // As tall as what it holds, up to the whole window.
    let w = 96u16.min(area.width.saturating_sub(4));
    let text_w = w.saturating_sub(6).max(1) as usize;
    let tall: usize = lines.iter().map(|l| l.width().max(1).div_ceil(text_w)).sum();
    let inner = card(f, area, w, (tall as u16).saturating_add(7), "details");
    let body = Rect::new(inner.x, inner.y, inner.width, inner.height.saturating_sub(2));
    let scroll = scroll.min((tall as u16).saturating_sub(body.height));
    Paragraph::new(lines).wrap(Wrap { trim: false }).scroll((scroll, 0)).render(body, f.buffer_mut());
    let mut pairs = vec![("esc", "close"), ("j/k", "scroll")];
    if p.fix.is_some() {
        pairs.insert(0, ("f", "fix"));
    }
    let is_machine = app.machines.iter().any(|m| m.name == machine);
    if is_machine {
        pairs.insert(usize::from(p.fix.is_some()), ("s", "shell"));
    }
    put(f.buffer_mut(), inner.x, inner.bottom() - 1, fitting_hints(&pairs, inner.width), inner.width);
}

fn draw_confirm(f: &mut Frame, area: Rect, machine: &str, p: &Problem) {
    let Some(fix) = &p.fix else { return };
    let mut lines = vec![
        Line::from(vec![
            Span::styled("On ", st(TEXT)),
            Span::styled(machine.to_string(), bold(st(tab_for(machine)))),
            Span::styled(", rounds will run:", st(TEXT)),
        ]),
        Line::default(),
        Line::styled(format!("  $ {}", fix.command), bold(st(LIVE))),
        Line::default(),
        Line::styled(fix.what.clone(), st(SECONDARY)),
    ];
    if fix.disruptive {
        lines.push(Line::default());
        lines.push(Line::styled("This takes the machine or a service away for a while.", bold(st(ERR))));
    }
    lines.push(Line::default());
    lines.push(Line::styled("It runs right here, so you can type a password if sudo asks.", faint()));
    let w = 76u16;
    let text_w = w.saturating_sub(6).max(1) as usize;
    let h: u16 = lines.iter().map(|l| (l.width().max(1).div_ceil(text_w)) as u16).sum::<u16>() + 6;
    let inner = card(f, area, w, h, "run this fix?");
    let body = Rect::new(inner.x, inner.y, inner.width, inner.height.saturating_sub(2));
    Paragraph::new(lines).wrap(Wrap { trim: false }).render(body, f.buffer_mut());
    put(f.buffer_mut(), inner.x, inner.bottom() - 1, hints(&[("y", "run it"), ("n", "cancel")]), inner.width);
}

const KEYS: &[(&str, &str)] = &[
    ("j k  ↑ ↓", "move"),
    ("tab  h l", "machines ⇄ problems"),
    ("enter", "details: what it means and what rounds sees"),
    ("f", "fix it: shows the exact command, runs only after y"),
    ("s", "open a shell on that machine"),
    ("i", "ignore this problem (press again to bring it back)"),
    (".", "show or hide ignored problems"),
    ("r", "check every machine again (it also does every 5 minutes)"),
    ("q", "quit"),
];

fn draw_help(f: &mut Frame, area: Rect) {
    let inner = card(f, area, 72, KEYS.len() as u16 + 8, "keys");
    let mut lines: Vec<Line> = KEYS
        .iter()
        .map(|(k, l)| Line::from(vec![Span::styled(format!("{k:<10}"), bold(st(LIVE))), Span::styled(*l, st(TEXT))]))
        .collect();
    lines.push(Line::default());
    lines.push(Line::styled("rounds only reads, until you press f and then y.", faint()));
    lines.push(Line::default());
    lines.push(Line::styled("Press any key to close.", meta()));
    Paragraph::new(lines).render(inner, f.buffer_mut());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_drop_from_the_end() {
        let pairs = [("f", "fix"), ("q", "quit")];
        assert_eq!(fitting_hints(&pairs, 100).width(), "f fix   q quit".len());
        assert_eq!(fitting_hints(&pairs, 8).width(), "f fix".len());
        assert_eq!(fitting_hints(&pairs, 2).width(), 0);
    }
}
