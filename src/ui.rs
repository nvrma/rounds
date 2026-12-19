//! Drawing. Nothing here changes state.

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Widget, Wrap};

use crossterm::event::KeyCode;

use crate::app::{Act, AddForm, App, Done, Popup, Row, now};
use crate::checks::{self, Covered, Problem, Severity, span};
use crate::machines::{Machine, Source, State};
use crate::theme::*;

const MIN_W: u16 = 50;
const MIN_H: u16 = 12;

pub(crate) const SPIN: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub(crate) fn bold(s: Style) -> Style {
    s.add_modifier(Modifier::BOLD)
}

/// Draw `line` at (x, y), cut to `w` columns.
pub(crate) fn put(buf: &mut Buffer, x: u16, y: u16, line: Line, w: u16) {
    buf.set_line(x, y, &line, w);
}

/// Draw `line` centred in `area` on row `y`.
pub(crate) fn centre(buf: &mut Buffer, area: Rect, y: u16, line: Line) {
    let w = (line.width() as u16).min(area.width);
    put(buf, area.x + (area.width - w) / 2, y, line, w);
}

/// A rule across `w` columns: `─────`.
pub(crate) fn rule(buf: &mut Buffer, x: u16, y: u16, w: u16, style: Style) {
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
pub(crate) fn hints(pairs: &[(&str, &str)]) -> Line<'static> {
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
        "space" => Some(KeyCode::Char(' ')),
        "←" => Some(KeyCode::Left),
        k if k.chars().count() == 1 => k.chars().next().map(KeyCode::Char),
        _ => None,
    }
}

/// Draw the hints that fit, each one a button for the mouse. Returns the
/// width used.
pub(crate) fn put_hints(
    buf: &mut Buffer,
    app: &App,
    x: u16,
    y: u16,
    w: u16,
    pairs: &[(&str, &str)],
    popup: bool,
) -> u16 {
    let n = fitting(pairs, w);
    let line = hints(&pairs[..n]);
    let used = line.width() as u16;
    put(buf, x, y, line, w);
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
    used
}

/// Hints centred on row `y` of `area`.
pub(crate) fn centre_hints(buf: &mut Buffer, app: &App, area: Rect, y: u16, pairs: &[(&str, &str)]) {
    let n = fitting(pairs, area.width);
    let w = hints(&pairs[..n]).width() as u16;
    put_hints(buf, app, area.x + (area.width - w) / 2, y, w, &pairs[..n], false);
}

fn ago(at: i64) -> String {
    let s = now() - at;
    if s < 60 { "just now".into() } else { format!("{} ago", span(s)) }
}

/// Split `text` into lines of at most `w` columns, at spaces.
pub(crate) fn wrap(text: &str, w: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let need = line.chars().count() + usize::from(!line.is_empty()) + word.chars().count();
        if need > w && !line.is_empty() {
            out.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        out.push(line);
    }
    out
}

fn cut(s: &str, w: usize) -> String {
    if s.chars().count() <= w { s.to_string() } else { s.chars().take(w.saturating_sub(1)).collect::<String>() + "…" }
}

/// A bar of `w` cells, `done` of `total` filled: `▰▰▰▱▱`.
pub(crate) fn bar(done: usize, total: usize, w: usize) -> (String, String) {
    let filled = if total == 0 { w } else { (done * w).div_ceil(total).min(w) };
    let filled = if done < total { filled.min(w - 1) } else { filled };
    ("▰".repeat(filled), "▱".repeat(w - filled))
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
    if let Some(setup) = &app.setup {
        crate::onboarding::draw(f, app, setup);
        if let Some(Popup::Add(form)) = &app.popup {
            draw_add(f, app, area, form);
        }
        return;
    }
    let header = Rect::new(area.x, area.y, area.width, 2);
    let strip = Rect::new(area.x + 1, area.y + 2, area.width - 2, 1);
    let footer = Rect::new(area.x, area.bottom() - 1, area.width, 1);
    let body = Rect::new(area.x + 1, area.y + 4, area.width - 2, area.height - 5);

    let buf = f.buffer_mut();
    draw_header(buf, app, header);
    draw_strip(buf, app, strip);
    app.hit(body, Act::Queue, false);
    draw_queue(buf, app, body);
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

/// The top bar: a verdict on the left, the round on the right.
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
        spans.push(Span::raw("   "));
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
    let left = Line::from(spans);
    let lw = left.width() as u16;
    put(buf, area.x, area.y, left, area.width);

    // The round: how much of it you've handled, then when it was checked.
    let n = app.machines.len();
    let checking = app.checking();
    let (handled, total) = app.progress();
    let mut right = Vec::new();
    if total > 0 {
        let (a, b) = bar(handled, total, 6);
        right.push(Span::styled("round ", meta()));
        right.push(Span::styled(a, st(OK)));
        right.push(Span::styled(b, faint()));
        right.push(Span::styled(format!(" {handled} of {total} handled"), st(SECONDARY)));
        right.push(Span::styled("  ·  ", faint()));
    }
    let when = if app.discovering && n <= 1 {
        format!("{} finding machines", SPIN[app.frame() % SPIN.len()])
    } else if checking > 0 {
        format!("{} checking {checking} of {n}", SPIN[app.frame() % SPIN.len()])
    } else if let Some(at) = app.checked_at() {
        format!("{n} machine{} · checked {}", if n == 1 { "" } else { "s" }, ago(at))
    } else {
        String::new()
    };
    right.push(Span::styled(format!("{when} "), meta()));
    let mut r = Line::from(right.clone());
    // Drop the round when there isn't room for both.
    if lw + r.width() as u16 + 2 > area.width {
        r = Line::from(right.split_off(right.len() - 1));
    }
    let w = r.width() as u16;
    if lw + w + 2 <= area.width {
        put(buf, area.right() - w, area.y, r, w);
    }
    rule(buf, area.x, area.y + 1, area.width, faint());
}

/// The mark in front of a machine: how it is, at a glance.
pub(crate) fn machine_mark(m: &Machine) -> Span<'static> {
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

fn open_here(app: &App, m: &Machine) -> usize {
    m.state_problem()
        .into_iter()
        .chain(m.problems.iter().cloned())
        .filter(|p| p.severity > Severity::Info && !app.ignored.contains(&m.name, &p.key))
        .count()
}

/// The machines as a strip of chips: `all 4 │ ● nas 1 │ ● web 2`. The one
/// shown is lit; clicking one shows it.
fn draw_strip(buf: &mut Buffer, app: &App, area: Rect) {
    let mut chips: Vec<(Vec<Span<'static>>, usize)> = Vec::new();
    let total = app.open_count();
    let mut all = vec![Span::styled("all", bold(st(TEXT)))];
    if total > 0 {
        all.push(Span::styled(format!(" {total}"), bold(st(WARN))));
    }
    chips.push((all, 0));
    for (i, m) in app.machines.iter().enumerate() {
        let mark = if m.state == State::Checked && open_here(app, m) == 0 {
            Span::styled("●", st(OK))
        } else {
            machine_mark(m)
        };
        let mut c = vec![mark, Span::raw(" "), Span::styled(m.name.clone(), st(tab_for(&m.name)))];
        if matches!(m.state, State::Checking) && m.checked_at.is_some() {
            c.push(Span::styled(format!(" {}", SPIN[app.frame() % SPIN.len()]), faint()));
        } else {
            let n = open_here(app, m);
            if n > 0 {
                c.push(Span::styled(format!(" {n}"), bold(st(WARN))));
            }
        }
        chips.push((c, i + 1));
    }
    let width = |c: &[Span]| c.iter().map(|s| s.width() as u16).sum::<u16>() + 2;
    // Start late enough that the lit chip fits.
    let mut start = 0;
    let fits =
        |from: usize| chips[from..=app.machine_sel.min(chips.len() - 1)].iter().map(|(c, _)| width(c) + 1).sum::<u16>();
    while start < app.machine_sel && fits(start) + 2 > area.width {
        start += 1;
    }
    let mut x = area.x;
    if start > 0 {
        put(buf, x, area.y, Line::styled("‹ ", faint()), 2);
        x += 2;
    }
    for (c, i) in &chips[start..] {
        let w = width(c);
        if x + w + 2 > area.right() {
            put(buf, area.right() - 1, area.y, Line::styled("›", faint()), 1);
            break;
        }
        let lit = *i == app.machine_sel;
        let style = if lit { Style::new().bg(ROW_SEL).add_modifier(Modifier::BOLD) } else { Style::new() };
        let mut spans = vec![Span::raw(" ")];
        spans.extend(c.iter().cloned());
        spans.push(Span::raw(" "));
        let r = Rect::new(x, area.y, w, 1);
        Paragraph::new(Line::from(spans)).style(style).render(r, buf);
        app.hit(r, Act::Machine(*i), false);
        x += w;
        if x < area.right() {
            buf[(x, area.y)].set_symbol("│").set_style(faint());
        }
        x += 1;
    }
}

/// One part of the queue, top to bottom.
enum Item {
    Gap,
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
            Span::styled("set aside", faint())
        } else {
            match sev {
                Severity::Critical => Span::styled("needs you now", bold(st(ERR))),
                Severity::Warning => Span::styled("needs you soon", bold(st(WARN))),
                Severity::Info => Span::styled("good to know", st(SECONDARY)),
            }
        };
        // Set-aside rows of every kind go under one heading.
        let n = if ignored { rows.len() - i } else { n };
        if i > 0 {
            out.push(Item::Gap);
        }
        out.push(Item::Heading(head, n));
        out.extend((i..i + n).map(Item::Problem));
        i += n;
    }
    out
}

/// What opens under the picked problem: what it means and how to fix it.
fn card_lines(app: &App, row: &Row, w: usize) -> Vec<Line<'static>> {
    let p = &row.problem;
    let mut out = Vec::new();
    if !p.detail.is_empty() {
        out.push(Line::styled(cut(&p.detail, w), st(SECONDARY)));
    }
    if !p.explain.is_empty() {
        let lines = wrap(&p.explain, w);
        let n = lines.len();
        for (i, l) in lines.into_iter().take(3).enumerate() {
            let l = if i == 2 && n > 3 { cut(&format!("{l} …"), w) } else { l };
            out.push(Line::styled(l, st(TEXT)));
        }
    }
    match &p.fix {
        Some(fix) => {
            let place = if fix.here { "on this computer" } else { "" };
            out.push(Line::from(vec![
                Span::styled(cut(&format!("$ {}", fix.command), w.saturating_sub(place.len() + 2)), bold(st(LIVE))),
                Span::styled(if place.is_empty() { String::new() } else { format!("  {place}") }, faint()),
            ]));
            if fix.disruptive {
                out.push(Line::styled("This takes the machine or a service away for a while.", st(ERR)));
            }
        }
        None if p.look.is_some() => {
            out.push(Line::styled("No one-key fix. Enter shows what rounds sees there.", faint()))
        }
        None => {}
    }
    let _ = app;
    out
}

fn card_hints(row: &Row) -> Vec<(&'static str, &'static str)> {
    let mut pairs = vec![("enter", "details")];
    if row.problem.fix.is_some() {
        pairs.push(("f", "fix"));
    }
    if row.ignored {
        pairs.push(("i", "bring back"));
    } else {
        pairs.push(("z", "later"));
        pairs.push(("i", "ignore"));
    }
    pairs.push(("s", "shell"));
    pairs
}

fn draw_queue(buf: &mut Buffer, app: &App, area: Rect) {
    let rows = app.rows();
    if rows.is_empty() {
        let used = draw_empty(buf, app, area);
        let rest = Rect::new(area.x, area.y + used, area.width, area.height.saturating_sub(used));
        draw_done(buf, app, rest);
        return;
    }
    let sel = app.sel.min(rows.len() - 1);
    let name_w = rows.iter().map(|r| app.machines[r.machine].name.chars().count()).max().unwrap_or(0).min(16);
    let text_x = 4 + name_w as u16 + 2;
    let card_w = area.width.saturating_sub(text_x + 1) as usize;
    let card = card_lines(app, &rows[sel], card_w);
    let items = items(&rows);
    let sel_at = items.iter().position(|it| matches!(it, Item::Problem(n) if *n == sel)).unwrap_or(0);
    // A blank line after the open card, unless a gap comes next anyway.
    let space = u16::from(matches!(items.get(sel_at + 1), Some(Item::Problem(_))));
    let height = |it: &Item| match it {
        Item::Problem(n) if *n == sel => 2 + card.len() as u16 + space,
        _ => 1,
    };
    let total: u16 = items.iter().map(height).sum();
    let overflow = total > area.height;
    let list = if overflow { Rect { height: area.height.saturating_sub(1), ..area } } else { area };
    // Start where the picked problem, and its heading, still fit.
    let mut start = 0;
    let bottom = |from: usize| items[from..=sel_at].iter().map(height).sum::<u16>();
    while start < sel_at && bottom(start) > list.height {
        start += 1;
    }
    let mut y = list.y;
    for item in &items[start..] {
        let h = height(item);
        if y + h > list.bottom() {
            break;
        }
        match item {
            Item::Gap => {}
            Item::Heading(head, n) => {
                section(buf, list.x, y, list.width, head.clone(), Some(Span::styled(format!("{n}"), faint())));
            }
            Item::Problem(n) => {
                let row = &rows[*n];
                let picked = *n == sel;
                let m = &app.machines[row.machine];
                let p = &row.problem;
                let r = Rect::new(list.x, y, list.width, h);
                if picked {
                    for dy in 0..h - space {
                        for x in r.x..r.right() {
                            buf[(x, y + dy)].set_bg(ROW_SEL);
                        }
                    }
                }
                let mark_style = if row.ignored { faint() } else { severity(p.severity) };
                let title_style = if row.ignored {
                    faint()
                } else if picked {
                    bold(st(TEXT))
                } else {
                    st(TEXT)
                };
                let tail = if row.ignored {
                    match app.ignored.until(&m.name, &p.key) {
                        Some(t) => format!("back in {}", span(t - now())),
                        None => "ignored".to_string(),
                    }
                } else if p.fix.is_some() && !picked {
                    "f fix".to_string()
                } else {
                    String::new()
                };
                let room = (list.width as usize).saturating_sub(text_x as usize + tail.len() + 2);
                put(
                    buf,
                    list.x,
                    y,
                    Line::from(vec![
                        Span::styled(if picked { "▌ " } else { "  " }, st(LIVE)),
                        Span::styled(glyph(p.severity), mark_style),
                        Span::raw(" "),
                        Span::styled(format!("{:<name_w$}", cut(&m.name, name_w)), st(tab_for(&m.name))),
                        Span::raw("  "),
                        Span::styled(cut(&p.title, room), title_style),
                    ]),
                    list.width,
                );
                if !tail.is_empty() {
                    let tw = tail.chars().count() as u16;
                    let style = if row.ignored { meta() } else { st(LIVE) };
                    put(buf, list.right() - tw - 1, y, Line::styled(tail, style), tw);
                }
                if picked {
                    let cx = list.x + text_x;
                    for (i, l) in card.iter().enumerate() {
                        let cy = y + 1 + i as u16;
                        buf[(list.x, cy)].set_symbol("▌").set_style(st(LIVE));
                        put(buf, cx, cy, l.clone(), card_w as u16);
                    }
                    let hy = y + 1 + card.len() as u16;
                    buf[(list.x, hy)].set_symbol("▌").set_style(st(LIVE));
                    put_hints(buf, app, cx, hy, card_w as u16, &card_hints(row), false);
                }
                app.hit(Rect { height: h.saturating_sub(if picked { space } else { 0 }), ..r }, Act::Row(*n), false);
            }
        }
        y += h;
    }
    if overflow {
        let more = Line::styled(format!("{} of {} ↕", sel + 1, rows.len()), meta());
        let w = more.width() as u16;
        put(buf, list.right().saturating_sub(w), list.bottom(), more, w);
    } else if y + 2 < area.bottom() {
        draw_done(buf, app, Rect::new(area.x, y + 1, area.width, area.bottom() - y - 1));
    }
}

/// What went away this round, newest first.
fn draw_done(buf: &mut Buffer, app: &App, area: Rect) {
    if app.done.is_empty() || area.height < 2 {
        return;
    }
    section(
        buf,
        area.x,
        area.y,
        area.width,
        Span::styled("done this round", bold(st(OK))),
        Some(Span::styled(format!("{}", app.done.len()), faint())),
    );
    let name_w = app.done.iter().map(|d| d.machine.chars().count()).max().unwrap_or(0).min(16);
    let room = area.height as usize - 1;
    for (i, d) in app.done.iter().take(room).enumerate() {
        let Done { machine, title, at, fixed } = d;
        let how = if *fixed { format!("fixed · {}", ago(*at)) } else { format!("gone · {}", ago(*at)) };
        let tw = (area.width as usize).saturating_sub(name_w + 8 + how.len());
        let line = Line::from(vec![
            Span::styled("  ✓ ", st(OK)),
            Span::styled(format!("{:<name_w$}", cut(machine, name_w)), st(tab_for(machine))),
            Span::raw("  "),
            Span::styled(cut(title, tw), faint().add_modifier(Modifier::CROSSED_OUT)),
        ]);
        let y = area.y + 1 + i as u16;
        put(buf, area.x, y, line, area.width);
        let hw = how.chars().count() as u16;
        put(buf, area.right() - hw - 1, y, Line::styled(how, meta()), hw);
    }
}

/// When the queue is empty. Returns the rows it used.
fn draw_empty(buf: &mut Buffer, app: &App, area: Rect) -> u16 {
    let checking = app.checking();
    let lines = if app.machines.is_empty() || (checking > 0 && app.checked_at().is_none()) {
        vec![
            Line::styled(format!("{}  checking your machines", SPIN[app.frame() % SPIN.len()]), bold(st(TEXT))),
            Line::default(),
            Line::styled("disk · updates · reboot · services · containers · certificates", faint()),
        ]
    } else {
        let what = match app.only().and_then(|i| app.machines.get(i)) {
            Some(m) => format!("Nothing needs you on {}", m.name),
            None => "Nothing needs you".into(),
        };
        let n = app.machines.len();
        let next = match app.next_round() {
            Some(d) if d.as_secs() >= 60 => format!(" · next round in {}", span(d.as_secs() as i64)),
            Some(_) => " · next round in a moment".to_string(),
            None => String::new(),
        };
        let mut l = vec![
            Line::styled(format!("✓  {what}"), bold(st(OK))),
            Line::default(),
            Line::styled(format!("{n} machine{} checked{next}", if n == 1 { "" } else { "s" }), st(SECONDARY)),
        ];
        if app.ignored.len() > 0 && !app.show_ignored {
            l.push(Line::styled(format!("{} set aside · press . to see them", app.ignored.len()), faint()));
        }
        if app.machines.len() <= 1 && !app.discovering {
            l.push(Line::default());
            l.push(Line::styled("Only this computer is listed. Press a to add a machine.", st(SECONDARY)));
            l.push(Line::styled("rounds also finds every Host in ~/.ssh/config and your Tailscale machines.", faint()));
        }
        l
    };
    let h = lines.len() as u16;
    let space = if app.done.is_empty() { area.height } else { area.height.min(h + 6) };
    let y = area.y + space.saturating_sub(h) / 2;
    Paragraph::new(lines)
        .alignment(Alignment::Center)
        .wrap(Wrap { trim: true })
        .render(Rect::new(area.x, y, area.width, h.min(area.height)), buf);
    (y - area.y + h + 1).min(area.height)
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
    let aside = if app.show_ignored { "hide set aside" } else { "set aside" };
    let mut pairs = vec![("tab", "next machine"), ("a", "add"), ("r", "check again"), ("?", "help")];
    if app.ignored.len() > 0 || app.show_ignored {
        pairs.push((".", aside));
    }
    pairs.push(("q", "quit"));
    put_hints(buf, app, area.x + 1, area.y, area.width - 1, &pairs, false);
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
        None if cfg!(windows) => {
            Line::styled("rounds keeps it in %APPDATA%\\rounds\\machines. Nothing is installed on it.", faint())
        }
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
    ("j k  ↑ ↓", "pick a problem: it opens with what it means and its fix"),
    ("tab  h l", "next or previous machine (1-9 pick one, 0 or esc: all)"),
    ("enter", "details: what rounds sees there"),
    ("f", "fix it: shows the exact command, runs only after y"),
    ("z", "later: hide it until tomorrow"),
    ("i", "ignore it for good (press again to bring it back)"),
    (".", "show or hide what you set aside"),
    ("s", "open a shell on that machine"),
    ("m", "about the machine: what rounds can check there"),
    ("a", "add a machine"),
    ("x", "remove or hide the machine shown"),
    ("r", "check every machine again (it also does every 5 minutes)"),
    ("w", "the welcome and setup again"),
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
    lines.push(Line::styled("Press w for the welcome again, any other key to close.", meta()));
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
