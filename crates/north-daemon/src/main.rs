//! North daemon entry point. The stock daemon requires Linux.

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    north_daemon::start()
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("northd: the stock daemon requires Linux");
    std::process::ExitCode::FAILURE
}
