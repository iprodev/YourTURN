//! Console-only variant of `yourturn`.
//!
//! Identical features, but always a console program. On Windows this is the
//! one to use in scripts, services and terminals that should wait for the
//! server to exit. Without a command it prints help instead of opening the
//! desktop app (`yourturn-cli gui` still opens it).

fn main() -> std::process::ExitCode {
    yourturn::app::run(yourturn::app::DefaultMode::Help)
}
