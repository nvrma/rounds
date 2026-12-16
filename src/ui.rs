//! Drawing. Nothing here changes state.

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Widget, Wrap};

use crossterm::event::KeyCode;

use crate::app::{Act, AddForm, App, Focus, Popup, Row, now};
use crate::checks::{self, Covered, Problem, Severity, span};
use crate::machines::{Machine, Source, State};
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

/// A rule across `w` columns: `─────`.
fn rule(buf: &mut Buffer, x: u16, y: u16, w: u16, style: Style) {
    for i in 0..w {
        buf[(x + i, y)].set_symbol("─").set_style(style);
    }
}

/// A section label with a rule after it: `now ──────────── 4`.
fn section(buf: &mut Buffer, x: u16, y: u16, w: u16, label: Span<'static>, right: Option<Span<'static>>) {
    let lw = label.width() as u16;
    put(buf, x, y, Line::from(label), w);
    let rw = right.as_ref().map(|r| r.width() as u16 + 1).unwrap_or(0);
    let start = x + lw + 1;
    let end = (x + w).saturating_sub(rw);
    if end > start + 1 {
        rule(buf, start, y, end - start - 1, faint());
    }
    if let Some(r) = right {
        let w2 = r.width() as u16;
        put(buf, x + w - w2, y, Line::from(r), w2);
    }
}

/// Key hints drawn as keycaps: ` f ` fix. Each one is also a button.
fn hints(pairs: &[(&str, &str)]) -> Line<'static> {
    let mut spans = Vec::new();
    for (i, (k, l)) in pairs.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw("  "));
        }
        spans.push(Span::styled(format!(" {k} "), keycap()));
        spans.push(Span::styled(format!(" {l}"), st(SECONDARY)));
    }
    Line::from(spans)
}

/// Only the hints that fit, dropping from the end.
#[cfg(test)]
fn fitting_hints(pairs: &[(&str, &str)], w: u16) -> Line<'static> {
    hints(&pairs[..fitting(pairs, w)])
}

fn fitting(pairs: &[(&str, &str)], w: u16) -> usize {
    let mut n = pairs.len();
    while n > 0 && hints(&pairs[..n]).width() as u16 > w {
        n -= 1;
    }
    n
}

/// The key a hint stands for, so clicking the hint presses it.
fn key_of(label: &str) -> Option<KeyCode> {
    match label {
        "enter" => Some(KeyCode::Enter),
        "esc" => Some(KeyCode::Esc),
        "tab" => Some(KeyCode::Tab),
        k if k.chars().count() == 1 => k.chars().next().map(KeyCode::Char),
        _ => None,
    }
}

/// Draw the hints that fit, each one a button for the mouse.
fn put_hints(buf: &mut Buffer, app: &App, x: u16, y: u16, w: u16, pairs: &[(&str, &str)], popup: bool) {
    let n = fitting(pairs, w);
    put(buf, x, y, hints(&pairs[..n]), w);
    let mut at = x;
    for (i, (k, l)) in pairs[..n].iter().enumerate() {
        if i > 0 {
            at += 2;
        }
        let width = (k.chars().count() + 3 + l.chars().count()) as u16;
        if let Some(code) = key_of(k) {
            app.hit(Rect::new(at, y, width, 1), Act::Key(code), popup);
        }
        at += width;
    }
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
    let header = Rect::new(area.x, area.y, area.width, 2);
    let footer = Rect::new(area.x, area.bottom() - 1, area.width, 1);
    let body = Rect::new(area.x, area.y + 2, area.width, area.height - 3);
    let mw = MACHINES_W.min(body.width / 3);
    let left = Rect::new(body.x, body.y, mw, body.height);
    let right = Rect::new(body.x + mw + 1, body.y, body.width - mw - 1, body.height);

    app.hit(left, Act::Pane(Focus::Machines), false);
    app.hit(right, Act::Pane(Focus::Problems), false);
    let buf = f.buffer_mut();
    draw_header(buf, app, header);
    for y in body.top()..body.bottom() {
        buf[(body.x + mw, y)].set_symbol("│").set_style(faint());
    }
    draw_machines(buf, app, left);
    draw_problems(buf, app, right);
    draw_footer(buf, app, footer);

    match &app.popup {
        Some(Popup::Help) => draw_help(f, app, area),
        Some(Popup::Details { machine, problem, output, scroll }) => {
            draw_details(f, app, area, machine, problem, output.as_ref(), *scroll)
        }
        Some(Popup::Confirm { machine, problem }) => draw_confirm(f, app, area, machine, problem),
        Some(Popup::Machine { name, scroll }) => draw_machine_card(f, app, area, name, *scroll),
        Some(Popup::Add(form)) => draw_add(f, app, area, form),
        Some(Popup::Remove { name, added }) => draw_remove(f, app, area, name, *added),
        None => {}
    }
}

/// How many problems of each kind need you, on every machine.
fn counts(app: &App) -> [usize; 3] {
    let mut c = [0; 3];
    for r in crate::app::rows_of(&app.machines, None, &app.ignored, false) {
        c[r.problem.severity as usize] += 1;
    }
    c
}

/// The top bar: a dot in the colour of the worst problem, then the count of
/// each kind, then when everything was checked.
fn draw_header(buf: &mut Buffer, app: &App, area: Rect) {
    let [info, warn, crit] = counts(app);
    let dot = if crit > 0 {
        st(ERR)
    } else if warn > 0 {
        st(WARN)
    } else {
        st(OK)
    };
    let mut spans = vec![Span::styled(" ◉ ", bold(dot)), Span::styled("rounds", bold(st(TEXT))), Span::raw("   ")];
    if crit + warn == 0 {
        spans.push(Span::styled("✓ nothing needs you", st(OK)));
    }
    if crit > 0 {
        spans.push(Span::styled(format!("✗ {crit} now"), bold(st(ERR))));
        spans.push(Span::raw("   "));
    }
    if warn > 0 {
        spans.push(Span::styled(format!("! {warn} soon"), bold(st(WARN))));
        spans.push(Span::raw("   "));
    }
    if info > 0 {
        spans.push(Span::styled(format!("· {info} good to know"), st(SECONDARY)));
    }
    let n = app.machines.len();
    let checking = app.checking();
    let when = if app.discovering && n <= 1 {
        "finding machines…".to_string()
    } else if checking > 0 {
        format!("checking {checking} of {n}…")
    } else if let Some(at) = app.checked_at() {
        format!("checked {}", ago(at))
    } else {
        String::new()
    };
    let right = format!("{n} machine{} · {when} ", if n == 1 { "" } else { "s" });
    let left = Line::from(spans);
    let lw = left.width() as u16;
    put(buf, area.x, area.y, left, area.width);
    let r = Line::styled(right, meta());
    let w = r.width() as u16;
    if lw + w + 2 <= area.width {
        put(buf, area.right() - w, area.y, r, w);
    }
    rule(buf, area.x, area.y + 1, area.width, faint());
}

/// The mark in front of a machine: how it is, at a glance.
fn machine_mark(m: &Machine) -> Span<'static> {
    let worst = m.problems.iter().map(|p| p.severity).max();
    match &m.state {
        State::Waiting | State::Checking if m.checked_at.is_none() => Span::styled("◌", faint()),
        State::Failed(f) if f.serious => Span::styled("●", bold(st(ERR))),
        State::Failed(_) => Span::styled("●", bold(st(WARN))),
        State::Offline(_) => Span::styled("○", faint()),
        _ => match worst {
            Some(Severity::Critical) => Span::styled("●", bold(st(ERR))),
            Some(Severity::Warning) => Span::styled("●", bold(st(WARN))),
            _ => Span::styled("●", st(OK)),
        },
    }
}

/// The label over a list: bright when the list has the keys.
fn label(text: &str, focused: bool) -> Span<'static> {
    if focused { Span::styled(text.to_string(), bold(st(LIVE))) } else { Span::styled(text.to_string(), faint()) }
}

fn draw_machines(buf: &mut Buffer, app: &App, area: Rect) {
    let focused = app.focus == Focus::Machines;
    let inner = Rect::new(area.x + 1, area.y + 1, area.width.saturating_sub(2), area.height.saturating_sub(1));
    section(buf, inner.x, inner.y, inner.width, label("machines", focused), None);
    let list = Rect::new(inner.x, inner.y + 2, inner.width, inner.height.saturating_sub(2));
    let w = list.width;
    let mut lines: Vec<(Line, bool)> = Vec::new();
    let total = app.open_count();
    let all_count = if total > 0 { total.to_string() } else { String::new() };
    let pad = (w as usize).saturating_sub(16 + all_count.len());
    lines.push((
        Line::from(vec![
            Span::raw("  "),
            Span::styled("◎ all machines", bold(st(TEXT))),
            Span::raw(" ".repeat(pad)),
            Span::styled(all_count, bold(st(WARN))),
        ]),
        app.machine_sel == 0,
    ));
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
        let sel = app.machine_sel == i + 1;
        lines.push((
            Line::from(vec![
                Span::raw("  "),
                machine_mark(m),
                Span::raw(" "),
                Span::styled(name, if sel { bold(st(tab_for(&m.name))) } else { st(tab_for(&m.name)) }),
                Span::raw(" ".repeat(pad)),
                Span::styled(if checking { "… " } else { "  " }, faint()),
                Span::styled(count, bold(st(WARN))),
            ]),
            sel,
        ));
    }
    let visible = list.height as usize;
    let offset = app.machine_sel.saturating_sub(visible.saturating_sub(1));
    for (row, (line, selected)) in lines.into_iter().skip(offset).take(visible).enumerate() {
        let r = Rect::new(list.x, list.y + row as u16, w, 1);
        let style = if selected && focused { Style::new().bg(ROW_SEL) } else { Style::new() };
        Paragraph::new(line).style(style).render(r, buf);
        if selected {
            buf[(r.x, r.y)].set_symbol("▌").set_style(if focused { st(LIVE) } else { faint() });
        }
        app.hit(r, Act::Machine(row + offset), false);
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
        about.push(Line::styled("enter or m: about it", faint()));
        let used = (app.machines.len() + 1 - offset).min(visible) as u16;
        let h = about.len() as u16;
        if used + h + 2 < list.height {
            let r = Rect::new(list.x + 2, list.bottom() - h, w.saturating_sub(2), h);
            Paragraph::new(about).render(r, buf);
        }
    }
}

fn row_lines(app: &App, row: &Row, w: u16, name_w: usize, selected: bool) -> [Line<'static>; 2] {
    let m = &app.machines[row.machine];
    let p = &row.problem;
    let title = if row.ignored {
        faint()
    } else if selected {
        bold(st(TEXT))
    } else {
        st(TEXT)
    };
    let name: String = m.name.chars().take(name_w).collect();
    let room = (w as usize).saturating_sub(name_w + 4);
    let mut heading = p.title.clone();
    if heading.chars().count() > room {
        heading = heading.chars().take(room.saturating_sub(1)).collect::<String>() + "…";
    }
    let first = vec![
        Span::raw("  "),
        Span::styled(format!("{name:<name_w$}"), st(tab_for(&m.name))),
        Span::raw("  "),
        Span::styled(heading, title),
    ];
    let max = (w as usize).saturating_sub(name_w + 6);
    let mut detail = p.detail.clone();
    let fixable = p.fix.is_some() && !detail.starts_with("f ");
    let tail = if fixable { "f fixes it" } else { "" };
    let room = max.saturating_sub(if fixable { tail.len() + 3 } else { 0 });
    if detail.chars().count() > room {
        detail = detail.chars().take(room.saturating_sub(1)).collect::<String>() + "…";
    }
    let mut second = vec![Span::raw(" ".repeat(name_w + 4)), Span::styled(detail.clone(), faint())];
    if fixable {
        if !detail.is_empty() {
            second.push(Span::styled(" · ", faint()));
        }
        second.push(Span::styled(tail, if row.ignored { faint() } else { st(LIVE) }));
    }
    [Line::from(first), Line::from(second)]
}

/// One line of the problem list: a heading or a problem (two lines).
enum Item {
    Heading(Span<'static>, usize),
    Problem(usize),
}

fn items(rows: &[Row]) -> Vec<Item> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        let (sev, ignored) = (rows[i].problem.severity, rows[i].ignored);
        let n = rows[i..].iter().take_while(|r| r.problem.severity == sev && r.ignored == ignored).count();
        let head = if ignored {
            Span::styled("ignored", faint())
        } else {
            match sev {
                Severity::Critical => Span::styled("needs you now", bold(st(ERR))),
                Severity::Warning => Span::styled("needs you soon", bold(st(WARN))),
                Severity::Info => Span::styled("good to know", st(SECONDARY)),
            }
        };
        // Ignored rows of every kind go under one heading.
        let n = if ignored { rows.len() - i } else { n };
        out.push(Item::Heading(head, n));
        out.extend((i..i + n).map(Item::Problem));
        i += n;
    }
    out
}

fn height(item: &Item) -> u16 {
    match item {
        Item::Heading(..) => 1,
        Item::Problem(_) => 2,
    }
}

fn draw_problems(buf: &mut Buffer, app: &App, area: Rect) {
    let focused = app.focus == Focus::Problems;
    let rows = app.rows();
    let inner = Rect::new(area.x + 1, area.y + 1, area.width.saturating_sub(2), area.height.saturating_sub(1));
    let what = match app.only().and_then(|i| app.machines.get(i)) {
        Some(m) => format!("on {}", m.name),
        None => "on every machine".to_string(),
    };
    let right = if app.ignored.len() > 0 {
        let t = if app.show_ignored { "hide ignored".to_string() } else { format!("{} ignored", app.ignored.len()) };
        Some(Span::styled(t, meta()))
    } else {
        None
    };
    if let Some(r) = &right {
        let w = r.width() as u16;
        app.hit(Rect::new(inner.right() - w, inner.y, w, 1), Act::Key(KeyCode::Char('.')), false);
    }
    section(buf, inner.x, inner.y, inner.width, label(&what, focused), right);
    let list = Rect::new(inner.x, inner.y + 2, inner.width, inner.height.saturating_sub(2));
    if rows.is_empty() {
        return draw_empty(buf, app, list);
    }
    let items = items(&rows);
    let sel = app.sel.min(rows.len() - 1);
    let sel_at = items.iter().position(|it| matches!(it, Item::Problem(n) if *n == sel)).unwrap_or(0);
    // When the list doesn't fit, its last line says where you are in it.
    let total: u16 = items.iter().map(height).sum();
    let overflow = total > list.height;
    let list = if overflow { Rect { height: list.height.saturating_sub(1), ..list } } else { list };
    // Start where the selected problem, and its heading, still fit.
    let mut start = 0;
    let bottom = |from: usize| items[from..=sel_at].iter().map(height).sum::<u16>();
    while start < sel_at && bottom(start) > list.height {
        start += 1;
    }
    let name_w = rows.iter().map(|r| app.machines[r.machine].name.chars().count()).max().unwrap_or(0).min(16);
    let mut y = list.y;
    for item in &items[start..] {
        let h = height(item);
        if y + h > list.bottom() {
            break;
        }
        match item {
            Item::Heading(head, n) => {
                let r = Span::styled(format!("{n}"), faint());
                section(buf, list.x, y, list.width, head.clone(), Some(r));
            }
            Item::Problem(n) => {
                let row = &rows[*n];
                let r = Rect::new(list.x, y, list.width, 2);
                let selected = *n == sel;
                let style = if selected && focused { Style::new().bg(ROW_SEL) } else { Style::new() };
                Paragraph::new(row_lines(app, row, list.width, name_w, selected).to_vec()).style(style).render(r, buf);
                let bar = if row.ignored { faint() } else { severity(row.problem.severity) };
                let bar = if selected && focused { st(LIVE) } else { bar };
                for dy in 0..2 {
                    buf[(r.x, r.y + dy)].set_symbol(if selected { "▌" } else { "▏" }).set_style(bar);
                }
                app.hit(r, Act::Row(*n), false);
            }
        }
        y += h;
    }
    if overflow {
        let more = Line::styled(format!("{} of {} ↕", sel + 1, rows.len()), meta());
        let w = more.width() as u16;
        put(buf, list.right().saturating_sub(w), list.bottom(), more, w);
    }
}

fn draw_empty(buf: &mut Buffer, app: &App, inner: Rect) {
    let checking = app.checking();
    let lines = if app.machines.is_empty() || (checking > 0 && app.checked_at().is_none()) {
        vec![
            Line::styled("◌  checking your machines…", bold(st(TEXT))),
            Line::default(),
            Line::styled("disk · updates · reboot · services · containers · certificates", faint()),
        ]
    } else {
        let what = match app.only().and_then(|i| app.machines.get(i)) {
            Some(m) => format!("{} looks fine", m.name),
            None => "nothing needs you".into(),
        };
        let mut l = vec![
            Line::styled(format!("✓  {what}"), bold(st(OK))),
            Line::default(),
            Line::styled("Disk, updates, reboots, services, containers and certificates are all fine.", faint()),
        ];
        if app.machines.len() <= 1 && !app.discovering {
            l.push(Line::default());
            l.push(Line::styled("Only this computer is listed. Press a to add a machine.", st(SECONDARY)));
            l.push(Line::styled("rounds also finds every Host in ~/.ssh/config and your Tailscale machines.", faint()));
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
        put(
            buf,
            area.x + 1,
            area.y,
            Line::from(vec![Span::styled("› ", st(LIVE)), Span::styled(note.clone(), st(TEXT))]),
            area.width - 1,
        );
        return;
    }
    let pairs: &[(&str, &str)] = match app.focus {
        Focus::Problems if !app.rows().is_empty() => &[
            ("enter", "details"),
            ("f", "fix"),
            ("s", "shell"),
            ("i", "ignore"),
            ("a", "add machine"),
            ("r", "check again"),
            ("?", "help"),
            ("q", "quit"),
        ],
        Focus::Machines if app.machine_sel > 0 => &[
            ("enter", "about it"),
            ("s", "shell"),
            ("x", "remove"),
            ("a", "add machine"),
            ("r", "check again"),
            ("?", "help"),
            ("q", "quit"),
        ],
        _ => &[("a", "add machine"), ("r", "check again"), ("tab", "switch"), ("?", "help"), ("q", "quit")],
    };
    put_hints(buf, app, area.x + 1, area.y, area.width - 1, pairs, false);
}

// ------------------------------------------------------------------- popups

fn card(f: &mut Frame, app: &App, area: Rect, w: u16, h: u16, title: &str) -> Rect {
    let w = w.min(area.width.saturating_sub(4));
    let h = h.min(area.height.saturating_sub(2));
    let r = Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h);
    f.render_widget(Clear, r);
    app.hit(r, Act::Card, true);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(st(FOCUS_RULE))
        .title(Line::from(vec![Span::raw(" "), Span::styled(title.to_string(), bold(st(TEXT))), Span::raw(" ")]));
    let inner = block.inner(r);
    f.render_widget(block, r);
    Rect::new(inner.x + 2, inner.y + 1, inner.width.saturating_sub(4), inner.height.saturating_sub(2))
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
        lines.push(Line::styled("the fix", bold(st(SECONDARY))));
        lines.push(Line::styled(fix.what.clone(), st(TEXT)));
        lines.push(Line::styled(format!("$ {}", fix.command), st(LIVE)));
    }
    if p.look.is_some() {
        lines.push(Line::default());
        lines.push(Line::styled("what rounds sees", bold(st(SECONDARY))));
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
    let inner = card(f, app, area, w, (tall as u16).saturating_add(7), "details");
    let body = Rect::new(inner.x, inner.y, inner.width, inner.height.saturating_sub(2));
    let scroll = scroll.min((tall as u16).saturating_sub(body.height));
    Paragraph::new(lines).wrap(Wrap { trim: false }).scroll((scroll, 0)).render(body, f.buffer_mut());
    let mut pairs = vec![("esc", "close")];
    if p.fix.is_some() {
        pairs.insert(0, ("f", "fix"));
    }
    let is_machine = app.machines.iter().any(|m| m.name == machine);
    if is_machine {
        pairs.insert(usize::from(p.fix.is_some()), ("s", "shell"));
        pairs.insert(pairs.len() - 1, ("m", "machine"));
    }
    put_hints(f.buffer_mut(), app, inner.x, inner.bottom() - 1, inner.width, &pairs, true);
}

fn draw_confirm(f: &mut Frame, app: &App, area: Rect, machine: &str, p: &Problem) {
    let Some(fix) = &p.fix else { return };
    let place = if fix.here {
        vec![Span::styled("On this computer", bold(st(TEXT))), Span::styled(", for ", st(TEXT))]
    } else {
        vec![Span::styled("On ", st(TEXT))]
    };
    let mut first = place;
    first.push(Span::styled(machine.to_string(), bold(st(tab_for(machine)))));
    first.push(Span::styled(", rounds will run:", st(TEXT)));
    let mut lines = vec![
        Line::from(first),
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
    lines.push(Line::styled("It runs right here, so you can type a password if it asks for one.", faint()));
    let w = 76u16;
    let text_w = w.saturating_sub(6).max(1) as usize;
    let h: u16 = lines.iter().map(|l| (l.width().max(1).div_ceil(text_w)) as u16).sum::<u16>() + 6;
    let inner = card(f, app, area, w, h, "run this fix?");
    let body = Rect::new(inner.x, inner.y, inner.width, inner.height.saturating_sub(2));
    Paragraph::new(lines).wrap(Wrap { trim: false }).render(body, f.buffer_mut());
    put_hints(f.buffer_mut(), app, inner.x, inner.bottom() - 1, inner.width, &[("y", "run it"), ("n", "cancel")], true);
}

/// Everything rounds knows about one machine, and what it can check there.
fn draw_machine_card(f: &mut Frame, app: &App, area: Rect, name: &str, scroll: u16) {
    let Some(m) = app.machines.iter().find(|m| m.name == name) else { return };
    let mut lines = vec![
        Line::from(vec![
            Span::raw(" "),
            machine_mark(m),
            Span::raw(" "),
            Span::styled(m.name.clone(), bold(st(tab_for(&m.name)))),
        ]),
        Line::styled(format!("{} · {}", m.note, m.source.words()), meta()),
    ];
    if let Some(sys) = &m.system {
        let mut s = sys.name().to_string();
        if let Some(up) = sys.uptime() {
            s.push_str(&format!(" · up {up}"));
        }
        lines.push(Line::styled(s, st(SECONDARY)));
    }
    let state = match &m.state {
        State::Checking | State::Waiting => Some(("Checking it now…".to_string(), faint())),
        State::Failed(f) => Some((f.title.clone(), bold(st(if f.serious { ERR } else { WARN })))),
        State::Offline(t) => Some((format!("Offline · {t}"), st(SECONDARY))),
        State::Checked => m.checked_at.map(|at| (format!("checked {}", ago(at)), faint())),
    };
    if let Some((s, style)) = state {
        lines.push(Line::styled(s, style));
    }
    if let Some(p) = m.state_problem() {
        lines.push(Line::default());
        lines.push(Line::styled(p.explain.clone(), st(TEXT)));
        if p.fix.is_some() {
            lines.push(Line::styled("Close this and press f on its row to fix it.", st(LIVE)));
        }
    }
    if let Some(r) = &m.report {
        lines.push(Line::default());
        lines.push(Line::styled("what rounds checks here", bold(st(SECONDARY))));
        for (check, covered, text) in checks::coverage(r) {
            let (mark, style) = match covered {
                Covered::Yes => ("✓", st(OK)),
                Covered::NotHere => ("–", faint()),
                Covered::Missing => ("!", bold(st(WARN))),
            };
            lines.push(Line::from(vec![
                Span::styled(format!("{mark} "), style),
                Span::styled(format!("{:<13}", check.label()), st(TEXT)),
                Span::styled(text, if covered == Covered::Missing { st(WARN) } else { st(SECONDARY) }),
            ]));
        }
    }
    let open = m.problems.iter().filter(|p| !app.ignored.contains(&m.name, &p.key)).count();
    if m.report.is_some() {
        lines.push(Line::default());
        lines.push(Line::styled(
            match open {
                0 => "Nothing needs you here.".to_string(),
                1 => "1 problem is in the list.".to_string(),
                n => format!("{n} problems are in the list."),
            },
            st(SECONDARY),
        ));
    }
    let w = 80u16.min(area.width.saturating_sub(4));
    let text_w = w.saturating_sub(6).max(1) as usize;
    let tall: usize = lines.iter().map(|l| l.width().max(1).div_ceil(text_w)).sum();
    let inner = card(f, app, area, w, (tall as u16).saturating_add(7), "machine");
    let body = Rect::new(inner.x, inner.y, inner.width, inner.height.saturating_sub(2));
    let scroll = scroll.min((tall as u16).saturating_sub(body.height));
    Paragraph::new(lines).wrap(Wrap { trim: false }).scroll((scroll, 0)).render(body, f.buffer_mut());
    let remove = if matches!(m.source, Source::Added(_)) { "remove" } else { "hide" };
    let mut pairs = vec![("r", "check again"), ("x", remove), ("esc", "close")];
    if m.dest().is_some() || m.target == crate::probe::Target::Local {
        pairs.insert(0, ("s", "shell"));
    }
    put_hints(f.buffer_mut(), app, inner.x, inner.bottom() - 1, inner.width, &pairs, true);
}

fn draw_add(f: &mut Frame, app: &App, area: Rect, form: &AddForm) {
    let inner = card(f, app, area, 70, 16, "add a machine");
    let buf = f.buffer_mut();
    let w = inner.width;
    put(buf, inner.x, inner.y, Line::styled("The address you'd give ssh:", st(TEXT)), w);
    put(
        buf,
        inner.x,
        inner.y + 1,
        Line::styled("user@host, user@host:port, an IP, or a Host from ~/.ssh/config", faint()),
        w,
    );
    let field = |buf: &mut Buffer, y: u16, label: &str, value: &str, on: bool, n: u8| {
        let r = Rect::new(inner.x, y, w, 1);
        let label_style = if on { bold(st(LIVE)) } else { st(SECONDARY) };
        let max = (w as usize).saturating_sub(12);
        let shown: String = value.chars().rev().take(max).collect::<Vec<_>>().into_iter().rev().collect();
        let mut spans = vec![Span::styled(format!("{label:<9}"), label_style), Span::styled(shown, bold(st(TEXT)))];
        if on {
            spans.push(Span::styled("▏", st(LIVE)));
        }
        let style = if on { Style::new().bg(ROW_SEL) } else { Style::new() };
        Paragraph::new(Line::from(spans)).style(style).render(r, buf);
        app.hit(r, Act::Field(n), true);
    };
    field(buf, inner.y + 3, "address", &form.address, form.field == 0, 0);
    field(buf, inner.y + 5, "name", &form.name, form.field == 1, 1);
    put(buf, inner.x, inner.y + 6, Line::styled("what the list calls it", faint()), w);
    let say = match &form.error {
        Some(e) => Line::styled(e.clone(), bold(st(ERR))),
        None => Line::styled("rounds keeps it in ~/.config/rounds/machines. Nothing is installed on it.", faint()),
    };
    Paragraph::new(say).wrap(Wrap { trim: true }).render(Rect::new(inner.x, inner.y + 8, w, 2), buf);
    put_hints(
        buf,
        app,
        inner.x,
        inner.bottom() - 1,
        w,
        &[("enter", "add it"), ("tab", "next field"), ("esc", "cancel")],
        true,
    );
}

fn draw_remove(f: &mut Frame, app: &App, area: Rect, name: &str, added: bool) {
    let lines = if added {
        vec![
            Line::from(vec![
                Span::styled("Remove ", st(TEXT)),
                Span::styled(name.to_string(), bold(st(tab_for(name)))),
                Span::styled(" from rounds?", st(TEXT)),
            ]),
            Line::default(),
            Line::styled("rounds forgets the address you added. Nothing changes on the machine.", st(SECONDARY)),
        ]
    } else {
        vec![
            Line::from(vec![
                Span::styled("Hide ", st(TEXT)),
                Span::styled(name.to_string(), bold(st(tab_for(name)))),
                Span::styled("?", st(TEXT)),
            ]),
            Line::default(),
            Line::styled(
                "rounds stops listing and checking it. Your ssh config and Tailscale stay as they are.",
                st(SECONDARY),
            ),
            Line::styled(format!("To bring it back: rounds unhide {name}"), faint()),
        ]
    };
    let inner = card(f, app, area, 70, lines.len() as u16 + 7, if added { "remove machine?" } else { "hide machine?" });
    let body = Rect::new(inner.x, inner.y, inner.width, inner.height.saturating_sub(2));
    Paragraph::new(lines).wrap(Wrap { trim: false }).render(body, f.buffer_mut());
    let yes = if added { "remove it" } else { "hide it" };
    put_hints(f.buffer_mut(), app, inner.x, inner.bottom() - 1, inner.width, &[("y", yes), ("n", "cancel")], true);
}

const KEYS: &[(&str, &str)] = &[
    ("j k  ↑ ↓", "move"),
    ("tab  h l", "machines ⇄ problems"),
    ("enter", "details: what it means and what rounds sees"),
    ("f", "fix it: shows the exact command, runs only after y"),
    ("s", "open a shell on that machine"),
    ("i", "ignore this problem (press again to bring it back)"),
    (".", "show or hide ignored problems"),
    ("m", "about the machine: what rounds can check there"),
    ("a", "add a machine"),
    ("x", "remove or hide the picked machine"),
    ("esc", "back to all machines"),
    ("r", "check every machine again (it also does every 5 minutes)"),
    ("q", "quit"),
];

fn draw_help(f: &mut Frame, app: &App, area: Rect) {
    let inner = card(f, app, area, 76, KEYS.len() as u16 + 10, "keys");
    let mut lines: Vec<Line> = KEYS
        .iter()
        .map(|(k, l)| Line::from(vec![Span::styled(format!("{k:<10}"), bold(st(LIVE))), Span::styled(*l, st(TEXT))]))
        .collect();
    lines.push(Line::default());
    lines.push(Line::styled("Mouse: click to pick, click again to open, scroll to move.", st(SECONDARY)));
    lines.push(Line::styled("Every key hint at the bottom is a button too.", st(SECONDARY)));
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
        assert_eq!(fitting_hints(&pairs, 100).width(), " f  fix   q  quit".len());
        assert_eq!(fitting_hints(&pairs, 10).width(), " f  fix".len());
        assert_eq!(fitting_hints(&pairs, 2).width(), 0);
    }
}
