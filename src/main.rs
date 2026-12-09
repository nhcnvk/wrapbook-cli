fn main() {
    std::process::exit(wrapbook_cli::cli::run(std::env::args_os().collect()));
}
