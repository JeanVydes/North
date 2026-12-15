//! North daemon entry point. The sealed SQLite profile requires Linux.

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    north_daemon::start()
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("northd: sealed SQLite storage requires Linux");
    std::process::ExitCode::FAILURE
}
