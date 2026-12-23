mod app;
#[cfg(test)]
mod capture;
mod checks;
mod hosts;
mod ignore;
mod list;
mod machines;
mod onboarding;
mod probe;
mod tailscale;
mod theme;
mod ui;

use std::io::IsTerminal;
use std::sync::Arc;

use checks::Severity;

const HELP: &str = "\
rounds — one terminal screen for everything you run

USAGE:
    rounds                          start
    rounds --setup                  start with the welcome and setup again
    rounds --check                  check once, print what needs you, and exit
    rounds add <address> [name]     add a machine: user@host, user@host:port
    rounds remove <name>            remove a machine you added, or hide one
    rounds unhide <name>            show a hidden machine again
    rounds machines                 list the machines and where they come from
    rounds --version                print the version
    rounds --help                   print this help

rounds checks this computer, every Host in ~/.ssh/config (Include is
followed), your machines on Tailscale and the ones you add. Nothing is
installed on them: each check is a short read-only shell script sent over
your own ssh.

It looks at disk space, OS updates and pending reboots, failed services,
containers that are down or restarting, and TLS certificates close to
expiry. Everything that needs you is one queue: pick a problem and it
opens with what it means and the exact command that fixes it. f runs that
command only after you press y; z puts a problem off until tomorrow and i
ignores it for good.

The first time, rounds opens with a short setup: a welcome, the machines
to check (untick any you don't want) and the first round, live.

--check exits 0 when nothing needs you, 1 for warnings, 2 for anything
that needs you now, so it fits cron and scripts.

ENVIRONMENT:
    ROUNDS_CONFIG=<file>      use another ssh config (like ssh -F)
    ROUNDS_NO_TAILSCALE=1     don't list machines from Tailscale
    ROUNDS_NO_LOCAL=1         don't check this computer
    ROUNDS_IGNORE_FILE=<file> where ignored problems are kept
    ROUNDS_MACHINES_FILE=<file> where added and hidden machines are kept
    ROUNDS_NO_MOUSE=1         leave the mouse to the terminal
    ROUNDS_NO_SETUP=1         never open the first-run setup

Press ? inside the app for keys. The mouse works too.
";

/// Check every machine once and print the problems, for cron and scripts.
async fn check_once() -> anyhow::Result<i32> {
    let sock = probe::runtime_dir()?;
    let mut ms = machines::discover().await;
    let sem = Arc::new(tokio::sync::Semaphore::new(8));
    let results = futures::future::join_all(ms.iter().map(|m| {
        let (target, sock, sem, run) = (m.target.clone(), sock.clone(), sem.clone(), m.probeable());
        async move {
            if !run {
                return None;
            }
            let _permit = sem.acquire().await;
            Some(probe::probe(&target, &sock, false).await)
        }
    }))
    .await;
    for (m, r) in ms.iter_mut().zip(results) {
        if let Some(r) = r {
            app::apply(m, r, app::now());
        }
    }
    let ignored = ignore::Ignored::load();
    let rows = app::rows_of(&ms, None, &ignored, false);
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let paint = |code: &str, s: &str| if color { format!("\x1b[{code}m{s}\x1b[0m") } else { s.to_string() };
    let worst = rows.iter().map(|r| r.problem.severity).max();
    let open = rows.iter().filter(|r| r.problem.severity > Severity::Info).count();
    let n = ms.len();
    let head = match open {
        0 => "nothing needs you".to_string(),
        1 => "1 needs you".to_string(),
        k => format!("{k} need you"),
    };
    println!("{} · {head} · {n} machine{}", paint("1", "rounds"), if n == 1 { "" } else { "s" });
    let w = rows.iter().map(|r| ms[r.machine].name.chars().count()).max().unwrap_or(0);
    if !rows.is_empty() {
        println!();
    }
    for r in &rows {
        let p = &r.problem;
        let (code, mark) = match p.severity {
            Severity::Critical => ("1;31", "✗"),
            Severity::Warning => ("1;33", "!"),
            Severity::Info => ("2", "·"),
        };
        let name = &ms[r.machine].name;
        println!("{} {name:<w$}  {}", paint(code, mark), p.title);
        if !p.detail.is_empty() {
            println!("  {:<w$}  {}", "", paint("2", &p.detail));
        }
        if let Some(fix) = &p.fix {
            println!("  {:<w$}  {}", "", paint("33", &format!("fix: {}", fix.command)));
        }
    }
    Ok(match worst {
        Some(Severity::Critical) => 2,
        Some(Severity::Warning) => 1,
        _ => 0,
    })
}

/// `rounds add`, `remove`, `unhide` and `machines`.
async fn manage(args: &[String]) -> i32 {
    let mut list = list::List::load();
    let file = list.path().map(|p| p.display().to_string()).unwrap_or_else(|| "(no config folder)".into());
    let fail = |e: String| {
        eprintln!("rounds: {e}");
        1
    };
    match (args[0].as_str(), &args[1..]) {
        ("add", [address, rest @ ..]) if rest.len() <= 1 => {
            let a = match list::Address::parse(address) {
                Ok(a) => a,
                Err(e) => return fail(e),
            };
            let name = rest.first().cloned().unwrap_or_else(|| a.suggested_name());
            let taken: Vec<String> = machines::discover().await.into_iter().map(|m| m.name).collect();
            match list.add(&name, address, &taken) {
                Ok(()) => {
                    println!("Added {name} ({address}). It's in {file}.");
                    println!("Run `rounds` to check it. If it needs a login, press f there to set up your key.");
                    0
                }
                Err(e) => fail(e),
            }
        }
        ("remove", [name]) => match list.remove(name) {
            Ok(true) => {
                println!("Removed {name}.");
                0
            }
            Ok(false) => {
                println!("Hid {name}. To bring it back: rounds unhide {name}");
                0
            }
            Err(e) => fail(e),
        },
        ("unhide", [name]) => match list.unhide(name) {
            Ok(true) => {
                println!("{name} shows again.");
                0
            }
            Ok(false) => fail(format!("{name} isn't hidden.")),
            Err(e) => fail(e),
        },
        ("machines", []) => {
            let ms = machines::discover().await;
            let w = ms.iter().map(|m| m.name.chars().count()).max().unwrap_or(0);
            for m in &ms {
                println!("{:<w$}  {:<28}  {}", m.name, m.note, m.source.words());
            }
            for h in &list.hidden {
                println!("{h:<w$}  {:<28}  hidden: rounds unhide {h}", "");
            }
            println!("\nAdded and hidden machines are kept in {file}.");
            0
        }
        _ => fail(format!("try `rounds {} ...` as shown in `rounds --help`.", args[0])),
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if matches!(args.first().map(String::as_str), Some("add" | "remove" | "unhide" | "machines")) {
        std::process::exit(manage(&args).await);
    }
    let mut setup = false;
    if let Some(arg) = args.first() {
        match arg.as_str() {
            "--setup" if args.len() == 1 => setup = true,
            "-h" | "--help" => {
                print!("{HELP}");
                return Ok(());
            }
            "-V" | "--version" => {
                println!("rounds {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "-c" | "--check" => std::process::exit(check_once().await?),
            other => {
                eprintln!("rounds: unknown argument '{other}'\n\n{HELP}");
                std::process::exit(2);
            }
        }
    }
    if !std::io::stdout().is_terminal() {
        eprintln!("rounds: needs a terminal. Use `rounds --check` in scripts.");
        std::process::exit(2);
    }
    // ratatui::init sets a panic hook that restores the screen; this one
    // also gives the mouse back first.
    let mut terminal = ratatui::init();
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        app::mouse_off();
        hook(info);
    }));
    app::mouse_on();
    let result = app::run(&mut terminal, setup || onboarding::should_show()).await;
    app::mouse_off();
    // Says nothing if it fails: the window may be gone.
    let _ = ratatui::try_restore();
    // Terminal's own clean-up prints when it can't, which aborts if the window
    // is gone: put the cursor back here, and leave the rest.
    let _ = terminal.show_cursor();
    std::mem::forget(terminal);
    result
}
