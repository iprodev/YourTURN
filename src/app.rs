//! Shared entry point for both executables: decides between GUI and CLI.

use std::io::Write as _;
use std::process::ExitCode;

use clap::{CommandFactory, Parser};

use crate::cli::{self, Cli, Command};

/// What to do when the program is started without a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultMode {
    /// Open the desktop app (normal double-click start).
    Gui,
    /// Print help (console-only executable).
    Help,
}

/// Parses the command line and runs the GUI or a CLI command.
pub fn run(default_mode: DefaultMode) -> ExitCode {
    let parsed = Cli::try_parse();

    let opens_gui = match &parsed {
        Ok(cli) => match cli.command {
            Some(Command::Gui) => cfg!(feature = "gui"),
            None => default_mode == DefaultMode::Gui && cfg!(feature = "gui"),
            Some(_) => false,
        },
        Err(_) => false,
    };
    if !opens_gui {
        // In the windowed Windows build, connect to the terminal we were
        // started from so CLI output is visible.
        console::attach_to_parent();
    }

    let cli = match parsed {
        Ok(cli) => cli,
        Err(e) => {
            let _ = e.print();
            return if e.use_stderr() {
                ExitCode::from(2)
            } else {
                ExitCode::SUCCESS
            };
        }
    };

    match cli.command {
        Some(Command::Gui) | None if opens_gui => launch_gui(cli.config),
        Some(Command::Gui) => {
            let _ = writeln!(
                std::io::stderr(),
                "This build of YourTURN was compiled without the desktop app."
            );
            ExitCode::from(2)
        }
        None => {
            let _ = Cli::command().print_help();
            ExitCode::SUCCESS
        }
        Some(command) => cli::run(command, cli.config),
    }
}

#[cfg(feature = "gui")]
fn launch_gui(config: Option<std::path::PathBuf>) -> ExitCode {
    match crate::gui::run(config) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            console::attach_to_parent();
            let _ = writeln!(std::io::stderr(), "Could not open the desktop app: {e:#}");
            let _ = writeln!(
                std::io::stderr(),
                "Tip: use the command line instead, e.g. `yourturn start` (see `yourturn --help`)."
            );
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(feature = "gui"))]
fn launch_gui(_config: Option<std::path::PathBuf>) -> ExitCode {
    let _ = Cli::command().print_help();
    ExitCode::SUCCESS
}

mod console {
    /// Attaches to the console of the parent process (Windows windowed
    /// builds only; a no-op everywhere else and when a console exists).
    pub fn attach_to_parent() {
        #[cfg(windows)]
        {
            use std::io::Write as _;
            use std::sync::Once;
            use windows_sys::Win32::System::Console::{
                AttachConsole, GetConsoleWindow, ATTACH_PARENT_PROCESS,
            };
            static ONCE: Once = Once::new();
            ONCE.call_once(|| unsafe {
                if GetConsoleWindow().is_null() && AttachConsole(ATTACH_PARENT_PROCESS) != 0 {
                    // The shell has already printed its prompt; start on a new line.
                    let _ = writeln!(std::io::stderr());
                }
            });
        }
    }
}
