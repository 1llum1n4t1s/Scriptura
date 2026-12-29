use scriptura::{app, app_update, cli, connect, maintenance};
use std::process::ExitCode;

fn print(value: &serde_json::Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_default()
    );
}

fn main() -> ExitCode {
    let startup = app_update::startup();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = args.first().map(String::as_str);
    if let Some(name) = command.filter(|c| cli::is_command(c)) {
        let reply = cli::run(name, &args[1..]);
        if !reply.stdout.is_empty() {
            println!("{}", reply.stdout);
        }
        if !reply.stderr.is_empty() {
            eprintln!("{}", reply.stderr);
        }
        return ExitCode::from(reply.code as u8);
    }
    match command {
        Some("hook") => {
            maintenance::run();
            app_update::after_hook();
            ExitCode::SUCCESS
        }
        Some("update-apply") => match app_update::update_apply() {
            Ok(outcome) => {
                if !matches!(outcome, app_update::ApplyOutcome::Applied(_)) {
                    app_update::start_resident_after_logon_apply();
                }
                println!("{}", outcome.to_json());
                ExitCode::from(outcome.exit_code())
            }
            Err(e) => {
                app_update::start_resident_after_logon_apply();
                println!("{}", serde_json::json!({"status":"error","error":e}));
                ExitCode::from(1)
            }
        },
        Some("install") => match app::install() {
            Ok(v) => {
                print(&v);
                ExitCode::SUCCESS
            }
            Err(e) => fail(&e),
        },
        Some("connect") => match connect::run(&args[1..]) {
            Ok(v) => {
                print(&v);
                ExitCode::SUCCESS
            }
            Err(e) if args.iter().any(|a| a == "--json") => {
                print(&serde_json::json!({"ok": false, "error": e}));
                ExitCode::from(1)
            }
            Err(e) => fail(&e),
        },
        Some("ui") => ui_command(&args[1..]),
        Some("--version") | Some("-V") => {
            println!("scriptura {}", app::VERSION);
            ExitCode::SUCCESS
        }
        None if app_update::welcome(startup.first_run) => ExitCode::SUCCESS,
        _ => {
            println!("{}", scriptura::t!("cli.help", version = app::VERSION));
            ExitCode::SUCCESS
        }
    }
}

/// `scriptura ui`。feature "ui" を外したビルドでは、管理画面が含まれないことを伝えて終了 1。
#[cfg(feature = "ui")]
fn ui_command(args: &[String]) -> ExitCode {
    ExitCode::from(scriptura::ui::run(args).clamp(0, 255) as u8)
}

#[cfg(not(feature = "ui"))]
fn ui_command(_args: &[String]) -> ExitCode {
    fail(scriptura::t!("cli.ui.not_included"))
}

fn fail(message: &str) -> ExitCode {
    eprintln!("{message}");
    ExitCode::from(1)
}
