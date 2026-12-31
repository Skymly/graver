use graver_engine::Engine;
use graver_ipc::PIPE_NAME;
use graver_service::{ServiceError, serve_pipe, serve_stream, serve_test_pipe, user_pipe_name};

fn main() {
    if let Err(err) = run() {
        eprintln!("graver-service: {err}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), ServiceError> {
    match std::env::args().nth(1).as_deref() {
        Some("--help") | Some("-h") => {
            print_help();
            Ok(())
        }
        Some("--version") => {
            println!("graver-service {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("--stdio") => {
            let stdin = std::io::stdin();
            let stdout = std::io::stdout();
            serve_stream(&mut Engine::new(), stdin.lock(), stdout.lock())
        }
        Some("--pipe") | None => serve_pipe(&user_pipe_name()?),
        Some("--test-instance") => {
            let id = std::env::args()
                .nth(2)
                .and_then(|s| s.parse::<u32>().ok())
                .ok_or(std::io::ErrorKind::InvalidInput)
                .map_err(std::io::Error::from)?;
            let step = std::env::args()
                .nth(3)
                .map(|v| v.parse::<u16>())
                .transpose()
                .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
            serve_test_pipe(id, step)
        }
        Some(other) => {
            eprintln!("unknown argument: {other}");
            print_help();
            std::process::exit(2);
        }
    }
}

fn print_help() {
    println!(
        "\
Graver service {version}

Usage:
  graver-service            Listen on {pipe}.<SID>
  graver-service --stdio    Read the same frames from stdin
  graver-service --help

Each connection has its own composition session. Send start_pinyin for
offline Chinese input. Legacy sessions buffer characters.
",
        version = env!("CARGO_PKG_VERSION"),
        pipe = PIPE_NAME
    );
}
