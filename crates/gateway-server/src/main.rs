//! `aidigest` — the gateway binary.

use std::process::ExitCode;

use gateway_server::config::Config;
use gateway_server::telemetry;

const USAGE: &str = "\
aidigest — multi-vendor AI API gateway

USAGE:
    aidigest              Run the gateway (configured through the environment)
    aidigest --version
    aidigest --help

Required environment: DATABASE_URL, MASTER_KEY, ADMIN_TOKEN.
A `.env` file in the working directory is read if present.
Exits with status 2 when the configuration is invalid.
";

fn main() -> ExitCode {
    // Values already in the environment win over the file.
    let _ = dotenvy::dotenv();

    match std::env::args().nth(1).as_deref() {
        None => serve(),
        Some("--version" | "-V") => {
            println!("aidigest {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("--help" | "-h") => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("aidigest: unknown argument `{other}`\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn serve() -> ExitCode {
    let config = match Config::from_env() {
        Ok(config) => config,
        Err(error) => {
            telemetry::print_error(&format!("aidigest: configuration error: {error:#}"));
            return ExitCode::from(2);
        }
    };
    telemetry::init(config.log_format);

    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            telemetry::print_error(&format!("aidigest: could not start the async runtime: {error}"));
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(gateway_server::run(config)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(error = format!("{error:#}"), "the gateway stopped with an error");
            // Plainly as well, unless the log line above went to the journal,
            // where this would only repeat it.
            if !telemetry::logs_to_journal() {
                eprintln!("aidigest: {error:#}");
            }
            ExitCode::FAILURE
        }
    }
}
