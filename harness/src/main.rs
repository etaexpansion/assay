use std::process::ExitCode;

use assay::run::Environment;

fn main() -> ExitCode {
    assay::process::raise_file_limit();
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let environment =
        Environment::from(|name| std::env::var(name).ok().filter(|value| !value.is_empty()));
    match assay::cli::run(&arguments, &environment, &mut std::io::stdout()) {
        Ok(status) => ExitCode::from(status),
        Err(message) => {
            eprintln!("assay: {message}");
            ExitCode::from(2)
        }
    }
}
