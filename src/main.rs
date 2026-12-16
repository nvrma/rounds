mod app;
mod checks;
mod hosts;
mod ignore;
mod machines;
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
    rounds              start
    rounds --check      check once, print what needs you, and exit
    rounds --version    print the version
    rounds --help       print this help

rounds checks this computer, every Host in ~/.ssh/config (Include is
followed) and your machines on Tailscale. Nothing is installed on them:
each check is a short read-only shell script sent over your own ssh.

It looks at disk space, OS updates and pending reboots, failed services,
containers that are down or restarting, and TLS certificates close to
expiry. f shows the exact command that fixes a problem and runs it only
after you press y.

--check exits 0 when nothing needs you, 1 for warnings, 2 for anything
that needs you now, so it fits cron and scripts.

ENVIRONMENT:
    ROUNDS_CONFIG=<file>      use another ssh config (like ssh -F)
    ROUNDS_NO_TAILSCALE=1     don't list machines from Tailscale
    ROUNDS_NO_LOCAL=1         don't check this computer
    ROUNDS_IGNORE_FILE=<file> where ignored problems are kept

Press ? inside the app for keys.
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
            Some(probe::probe(&target, &sock).await)
        }
    }))
    .await;
    for (m, r) in ms.iter_mut().zip(results) {
        if let Some(r) = r {
            app::apply(m, r, app::now());
        }
    }
    for m in &ms {
        if let Some(d) = m.dest() {
            probe::close(d, &sock);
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

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    if let Some(arg) = std::env::args().nth(1) {
        match arg.as_str() {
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
    // ratatui::init sets a panic hook that restores the screen.
    let mut terminal = ratatui::init();
    let result = app::run(&mut terminal).await;
    ratatui::restore();
    result
}
