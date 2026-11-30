// Release builds with the desktop app are "windowed" programs on Windows, so
// double-clicking opens only the app window (no black console window).
// CLI commands still print to the terminal they were started from.
#![cfg_attr(
    all(windows, feature = "gui", not(debug_assertions)),
    windows_subsystem = "windows"
)]

fn main() -> std::process::ExitCode {
    yourturn::app::run(yourturn::app::DefaultMode::Gui)
}
