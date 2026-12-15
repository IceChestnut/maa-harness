use std::process::ExitCode;

const HELP: &str = "Usage: maa-harness [--help | --version]";

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    match (args.next(), args.next()) {
        (None, _) => println!("{HELP}"),
        (Some(arg), None) if arg == "--help" || arg == "-h" => println!("{HELP}"),
        (Some(arg), None) if arg == "--version" || arg == "-V" => {
            println!("maa-harness {}", env!("CARGO_PKG_VERSION"));
        }
        _ => {
            eprintln!("{HELP}");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}
