//! North daemon entry point. The sealed SQLite profile requires Linux.

#[cfg(target_os = "linux")]
mod config;
#[cfg(target_os = "linux")]
mod provider;
#[cfg(target_os = "linux")]
mod service;
#[cfg(target_os = "linux")]
mod wire;

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    service::start()
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("northd: sealed SQLite storage requires Linux");
    std::process::ExitCode::FAILURE
}
