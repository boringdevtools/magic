fn main() -> std::process::ExitCode {
    std::process::ExitCode::from(vv::cli::run(std::env::args().skip(1)))
}
