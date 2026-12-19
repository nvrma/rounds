//! Real captures of rounds' screens, for the README: each screen drawn into
//! a buffer from made-up machines, then written as an SVG picture. Run with
//!
//!     ROUNDS_CAPTURE=docs/screens cargo test capture -- --ignored
//!
//! The pictures are the app itself drawing, not drawings of it.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use tokio::sync::mpsc::unbounded_channel;

use crate::app::{App, Done, Popup, apply, now};
use crate::ignore::Ignored;
use crate::machines::{Machine, Source};
use crate::onboarding::{Env, Setup, Step};
use crate::probe::Target;

const W: u16 = 100;
const H: u16 = 28;

/// The dark palette of the website, ANSI slots 0 to 15.
fn rgb(i: u8) -> &'static str {
    match i {
        0 => "#101621",
        1 | 9 => "#f7768e",
        2 | 10 => "#9ece6a",
        3 | 11 => "#e0af68",
        4 | 12 => "#7aa2f7",
        5 | 13 => "#bb9af7",
        6 | 14 => "#7dcfff",
        7 => "#cdd0d6",
        8 => "#979ba3",
        _ => "#f8f8f8",
    }
}

const BG: &str = "#101621";
const FG: &str = "#f8f8f8";
const SEL: &str = "#2a303b";

/// One cell's look: foreground, background, bold, italic, keycap.
#[derive(Clone, PartialEq)]
struct Look {
    fg: Option<u8>,
    bg: Option<u8>,
    bold: bool,
    italic: bool,
    key: bool,
}

fn look(c: &ratatui::buffer::Cell) -> Look {
    let m = c.modifier;
    let idx = |col: Color| match col {
        Color::Indexed(i) => Some(i),
        _ => None,
    };
    let mut fg = idx(c.fg);
    // Dimmed text is the faint grey.
    if m.contains(Modifier::DIM) && fg.is_none() {
        fg = Some(8);
    }
    Look {
        fg,
        bg: idx(c.bg),
        bold: m.contains(Modifier::BOLD),
        italic: m.contains(Modifier::ITALIC),
        key: m.contains(Modifier::REVERSED),
    }
}

/// Rows of (text, look) runs.
fn runs(buf: &Buffer) -> Vec<Vec<(String, Look)>> {
    let a = buf.area;
    (0..a.height)
        .map(|y| {
            let mut row: Vec<(String, Look)> = Vec::new();
            for x in 0..a.width {
                let c = &buf[(x, y)];
                let l = look(c);
                match row.last_mut() {
                    Some((t, last)) if *last == l => t.push_str(c.symbol()),
                    _ => row.push((c.symbol().to_string(), l)),
                }
            }
            row
        })
        .collect()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

const CW: f32 = 8.4;
const CH: f32 = 18.0;
const PAD: f32 = 18.0;
const BAR: f32 = 30.0;

fn size(buf: &Buffer) -> (f32, f32) {
    let a = buf.area;
    (a.width as f32 * CW + PAD * 2.0, a.height as f32 * CH + PAD * 2.0 + BAR)
}

/// The window around the screen: a dark card with the three dots.
fn chrome(w: f32, h: f32, label: &str) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}" role="img" aria-label="{}">
<rect width="{w}" height="{h}" rx="10" fill="{BG}"/>
<rect x="0.5" y="0.5" width="{}" height="{}" rx="10" fill="none" stroke="#2a303b"/>
{DOTS}"##,
        esc(label),
        w - 1.0,
        h - 1.0,
    )
}

const DOTS: &str = r##"<circle cx="20" cy="16" r="5.5" fill="#f7768e"/><circle cx="38" cy="16" r="5.5" fill="#e0af68"/><circle cx="56" cy="16" r="5.5" fill="#9ece6a"/>
"##;

/// The window's title and every character of the screen, each placed on its
/// own column so the picture lines up whatever monospace font draws it.
fn screen(buf: &Buffer, title: &str) -> String {
    let (w, _) = size(buf);
    let mut out = format!(
        r##"<text x="{}" y="20" fill="#979ba3" font-family="ui-monospace, SFMono-Regular, Menlo, Consolas, monospace" font-size="12" text-anchor="middle">{}</text>
<g font-family="'JetBrains Mono', ui-monospace, SFMono-Regular, Menlo, Consolas, 'DejaVu Sans Mono', monospace" font-size="14">
"##,
        w / 2.0,
        esc(title)
    );
    for (y, row) in runs(buf).into_iter().enumerate() {
        let top = BAR + PAD + y as f32 * CH;
        let mut x = 0usize;
        for (text, l) in row {
            let n = text.chars().count();
            let (fg, bg) = if l.key {
                (l.bg.map(rgb).unwrap_or(BG), l.fg.map(rgb).unwrap_or(rgb(7)))
            } else {
                (l.fg.map(rgb).unwrap_or(FG), l.bg.map(|b| if b == 8 { SEL } else { rgb(b) }).unwrap_or(""))
            };
            if !bg.is_empty() {
                out.push_str(&format!(
                    r#"<rect x="{:.1}" y="{:.1}" width="{:.1}" height="{CH}" fill="{bg}"/>"#,
                    PAD + x as f32 * CW,
                    top,
                    n as f32 * CW
                ));
            }
            if !text.trim().is_empty() {
                let weight = if l.bold { r#" font-weight="700""# } else { "" };
                let style = if l.italic { r#" font-style="italic""# } else { "" };
                out.push_str(&format!(
                    r#"<text y="{:.1}" fill="{fg}"{weight}{style} xml:space="preserve">"#,
                    top + 13.5
                ));
                for (i, c) in text.chars().enumerate() {
                    if c != ' ' {
                        out.push_str(&format!(
                            r#"<tspan x="{:.1}">{}</tspan>"#,
                            PAD + (x + i) as f32 * CW,
                            esc(&c.to_string())
                        ));
                    }
                }
                out.push_str("</text>");
            }
            x += n;
        }
        out.push('\n');
    }
    out.push_str("</g>\n");
    out
}

/// A terminal window as an SVG.
fn svg(buf: &Buffer, title: &str) -> String {
    let (w, h) = size(buf);
    format!("{}{}</svg>\n", chrome(w, h, title), screen(buf, title))
}

/// Several screens in one window, shown one after another and looping, for
/// the top of the README. Each stays `hold` seconds and fades into the next.
fn tour(frames: &[(Buffer, String)], label: &str, hold: f32) -> String {
    let (w, h) = size(&frames[0].0);
    let n = frames.len() as f32;
    let total = hold * n;
    let fade = 0.4 / total * 100.0;
    let on = 100.0 / n;
    let mut out = chrome(w, h, label);
    // Without animation (a reader that has none), the first screen shows.
    out.push_str(&format!(
        "<style>.s{{opacity:0;animation:show {total}s infinite both}}.s0{{opacity:1}}\
         @keyframes show{{0%{{opacity:0}}{fade:.2}%{{opacity:1}}{on:.2}%{{opacity:1}}{:.2}%{{opacity:0}}100%{{opacity:0}}}}\
         @media (prefers-reduced-motion: reduce){{.s{{animation:none;opacity:0}}.s0{{opacity:1}}}}</style>\n",
        on + fade
    ));
    for (i, (buf, title)) in frames.iter().enumerate() {
        out.push_str(&format!(
            "<g class=\"s s{i}\" style=\"animation-delay:{:.1}s\"><rect x=\"1\" y=\"1\" width=\"{}\" height=\"{}\" rx=\"9\" fill=\"{BG}\"/>\n",
            i as f32 * hold,
            w - 2.0,
            h - 2.0
        ));
        // The title bar's dots stay; each screen brings its own title.
        out.push_str(&screen(buf, title));
        out.push_str("</g>\n");
    }
    out.push_str(DOTS);
    out.push_str("</svg>\n");
    out
}

fn draw(app: &App) -> Buffer {
    let mut t = Terminal::new(TestBackend::new(W, H)).unwrap();
    app.hits.borrow_mut().clear();
    t.draw(|f| crate::ui::draw(f, app)).unwrap();
    t.backend().buffer().clone()
}

fn save(dir: &Path, name: &str, title: &str, app: &App) -> (Buffer, String) {
    let buf = draw(app);
    std::fs::write(dir.join(format!("{name}.svg")), svg(&buf, title)).unwrap();
    (buf, title.to_string())
}

/// An openssl date, `Dec 25 10:00:00 2026 GMT`, this many days from now.
fn in_days(days: i64) -> String {
    let t = chrono::DateTime::from_timestamp(now() + days * 86_400 + 3600, 0).unwrap();
    t.format("%b %e %H:%M:%S %Y GMT").to_string()
}

fn machine(name: &str, note: &str, source: Source) -> Machine {
    let mut m = Machine::new(name, Target::Ssh(name.into()), note);
    m.source = source;
    m
}

/// Four made-up machines, each with what a homelab tends to have going on.
fn machines() -> Vec<Machine> {
    let t = now();
    let config = Source::Config(PathBuf::from("~/.ssh/config"));
    let mut nas = machine("nas", "nv@nas.lan", config.clone());
    apply(
        &mut nas,
        Ok(format!(
            "@@os\nkernel=Linux\npretty=Debian GNU/Linux 12 (bookworm)\nhost=nas\nhas=apt-get\nhas=systemctl\nhas=journalctl\nhas=openssl\n\
             now={t}\nboot={}\n\
             @@disk\n/dev/sda1 41152736 30880000 10272736 76% /\n/dev/md0 3906885632 3789679000 117206632 97% /srv\n\
             @@containers\nengine=docker\nctr|immich|running|Up 9 days (healthy)|ghcr.io/immich-app/immich-server:release\n\
             @@updates\nfetched|apt|{}\n\
             pkg|apt|openssl|3.0.15-1~deb12u1 Debian-Security:12/stable-security [amd64]\n\
             pkg|apt|libssl3|3.0.15-1~deb12u1 Debian-Security:12/stable-security [amd64]\n\
             pkg|apt|curl|7.88.1-10+deb12u8 Debian:12.8/stable [amd64]\n\
             pkg|apt|tzdata|2024b-0+deb12u1 Debian:12.8/stable [amd64]\n\
             @@end\n",
            t - 23 * 86_400,
            t - 2 * 3600
        )),
        t,
    );
    let mut web = machine("web", "tailscale · linux", Source::Tailnet);
    apply(
        &mut web,
        Ok(format!(
            "@@os\nkernel=Linux\npretty=Ubuntu 24.04.1 LTS\nhas=apt-get\nhas=systemctl\nhas=journalctl\nhas=openssl\nnow={t}\nboot={}\n\
             @@disk\n/dev/vda1 25155844 11320000 13835844 45% /\n\
             @@services\nsvc|failed|caddy.service|Caddy web server\n\
             @@reboot\nneeded=yes\nwhy=linux-image-6.8.0-51-generic\n\
             @@certs\ncert|/var/lib/caddy/.local/share/caddy/certificates/acme/example.net/example.net.crt|{}|CN=example.net\n\
             @@end\n",
            t - 41 * 86_400,
            in_days(6)
        )),
        t,
    );
    let mut pi = machine("pi", "pi@10.0.0.7", Source::Added("pi@10.0.0.7".into()));
    apply(
        &mut pi,
        Ok(format!(
            "@@os\nkernel=Linux\npretty=Debian GNU/Linux 12 (bookworm)\nhas=apt-get\nhas=systemctl\nhas=openssl\nnow={t}\nboot={}\n\
             @@disk\n/dev/mmcblk0p2 30316440 12100000 16950000 42% /\n\
             @@containers\nengine=docker\n\
             ctr|homeassistant|restarting|Restarting (1) 8 seconds ago|ghcr.io/home-assistant/home-assistant:stable\n\
             ctr|pihole|running|Up 6 days (healthy)|pihole/pihole:latest\n\
             @@end\n",
            t - 6 * 86_400
        )),
        t,
    );
    let mut vps = machine("vps", "root@203.0.113.40", config);
    apply(
        &mut vps,
        Ok(format!(
            "@@os\nkernel=Linux\npretty=Debian GNU/Linux 12 (bookworm)\nhas=apt-get\nhas=systemctl\nhas=openssl\nnow={t}\nboot={}\n\
             @@disk\n/dev/vda1 51475068 14100000 34800000 29% /\n@@updates\nfetched|apt|{t}\n@@end\n",
            t - 90 * 86_400
        )),
        t,
    );
    vec![nas, web, pi, vps]
}

#[test]
#[ignore]
fn capture() {
    let Some(out) = std::env::var_os("ROUNDS_CAPTURE").map(PathBuf::from) else { return };
    std::fs::create_dir_all(&out).unwrap();
    let (tx, _rx) = unbounded_channel();
    let mut app = App::new(tx, PathBuf::from("/nonexistent"));
    app.ignored = Ignored::at(None);
    app.machines = machines();
    app.started = Instant::now() - Duration::from_secs(3);
    app.last_round = Some(Instant::now() - Duration::from_secs(4));

    // The first-run setup.
    let env = Env {
        ssh: Some("OpenSSH_9.6p1".into()),
        key: Some("~/.ssh/id_ed25519".into()),
        hosts: 2,
        tailscale: Some(true),
    };
    let mut s = Setup::with(env);
    s.found = true;
    app.setup = Some(s.clone());
    let welcome = save(&out, "setup-welcome", "rounds — welcome", &app);
    s.step = Step::Machines;
    app.setup = Some(s.clone());
    let pick = save(&out, "setup-machines", "rounds — your machines", &app);
    app.setup = None;

    // The queue, with one fix already done this round.
    app.done.push(Done {
        machine: "vps".into(),
        title: "3 security updates (5 in all)".into(),
        at: now() - 90,
        fixed: true,
    });
    app.sel = 0;
    let queue = save(&out, "queue", "rounds — 4 machines", &app);

    // A problem's details, its fix, and one machine's card.
    let row = app.rows().into_iter().find(|r| r.problem.key == "svc:caddy.service").unwrap();
    app.sel = app.rows().iter().position(|r| r.problem.key == row.problem.key).unwrap();
    let selected = save(&out, "selected", "rounds — 4 machines", &app);
    app.popup = Some(Popup::Details {
        machine: "web".into(),
        problem: row.problem.clone(),
        output: Some(Ok(concat!(
            "× caddy.service - Caddy web server\n",
            "     Loaded: loaded (/usr/lib/systemd/system/caddy.service; enabled)\n",
            "     Active: failed (Result: exit-code) since Sat 2026-12-19 09:12:04 UTC; 2h ago\n",
            "    Process: 8211 ExecStart=/usr/bin/caddy run --environ --config /etc/caddy/Caddyfile\n",
            "\n",
            "Dec 19 09:12:04 web caddy[8211]: Error: loading initial config: loading new config:\n",
            "Dec 19 09:12:04 web caddy[8211]:   http app module: start: listening on :443:\n",
            "Dec 19 09:12:04 web caddy[8211]:   listen tcp :443: bind: address already in use\n",
            "Dec 19 09:12:04 web systemd[1]: caddy.service: Failed with result 'exit-code'.\n",
        )
        .into())),
        scroll: 0,
    });
    let details = save(&out, "details", "rounds — details", &app);
    app.popup = Some(Popup::Confirm { machine: "web".into(), problem: row.problem });
    let fix = save(&out, "fix", "rounds — fix", &app);
    app.popup = Some(Popup::Machine { name: "nas".into(), scroll: 0 });
    save(&out, "machine", "rounds — nas", &app);
    app.popup = Some(Popup::Help);
    save(&out, "help", "rounds — keys and mouse", &app);
    app.popup = None;

    // One machine at a time.
    app.machine_sel = 1;
    app.sel = 0;
    save(&out, "one-machine", "rounds — nas", &app);

    let frames = [welcome, pick, queue, selected, details, fix];
    std::fs::write(out.join("tour.svg"), tour(&frames, "rounds: what needs you, across your machines", 3.2)).unwrap();
}
