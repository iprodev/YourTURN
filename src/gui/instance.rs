//! One desktop app per settings file: starting YourTURN again while it runs
//! (maybe hidden in the tray) shows the running window instead of opening a
//! second one that would find its port taken.
//!
//! The running app listens on a localhost TCP port derived from the settings
//! file path; a new app that finds the port taken asks it to show itself.

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::time::Duration;

use eframe::egui;

const REQUEST: &str = "yourturn-show";
const REPLY: &str = "yourturn-ok";
const TIMEOUT: Duration = Duration::from_millis(800);

/// The outcome of [`claim`].
pub(crate) enum Claim {
    /// This is the only app: keep the listener until the window exists.
    First(TcpListener),
    /// Another app was found and has been asked to show its window.
    AlreadyRunning,
    /// Couldn't tell (the port is used by something else): run anyway.
    Unknown,
}

/// The port for a settings file, in 41000–48999. FNV-1a, so every build of
/// the app computes the same port.
fn port_for(config: Option<&Path>) -> u16 {
    let text = config
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in "YourTURN:".bytes().chain(text.bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    41000 + (hash % 8000) as u16
}

/// Becomes the running app, or wakes the one that already runs.
pub(crate) fn claim(config: Option<&Path>) -> Claim {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port_for(config)));
    if let Ok(listener) = TcpListener::bind(addr) {
        return Claim::First(listener);
    }
    match ask_to_show(addr) {
        Ok(true) => Claim::AlreadyRunning,
        _ => Claim::Unknown,
    }
}

fn ask_to_show(addr: SocketAddr) -> std::io::Result<bool> {
    let mut stream = TcpStream::connect_timeout(&addr, TIMEOUT)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.write_all(format!("{REQUEST}\n").as_bytes())?;
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply)?;
    Ok(reply.trim() == REPLY)
}

/// Answers other apps that start, by showing this window.
pub(crate) fn serve(listener: TcpListener, ctx: egui::Context) {
    let spawned = std::thread::Builder::new()
        .name("yourturn-instance".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = answer(stream, &ctx);
            }
        });
    if let Err(e) = spawned {
        log::debug!("single-instance listener not started: {e}");
    }
}

fn answer(stream: TcpStream, ctx: &egui::Context) -> std::io::Result<()> {
    stream.set_read_timeout(Some(TIMEOUT))?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line)?;
    if line.trim() != REQUEST {
        return Ok(());
    }
    super::show_window(ctx);
    (&stream).write_all(format!("{REPLY}\n").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_depend_on_the_settings_file() {
        let a = port_for(Some(Path::new("/home/a/.config/yourturn/config.toml")));
        let b = port_for(Some(Path::new("/home/b/.config/yourturn/config.toml")));
        assert_ne!(a, b);
        assert!((41000..49000).contains(&a));
        assert_eq!(
            a,
            port_for(Some(Path::new("/home/a/.config/yourturn/config.toml")))
        );
    }

    #[test]
    fn a_second_app_wakes_the_first() {
        let config = std::env::temp_dir().join(format!("yourturn-instance-{}", std::process::id()));
        let Claim::First(listener) = claim(Some(&config)) else {
            panic!("the first claim must win");
        };
        // A stand-in for the running app: answer one request.
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            assert_eq!(line.trim(), REQUEST);
            (&stream)
                .write_all(format!("{REPLY}\n").as_bytes())
                .unwrap();
        });
        assert!(matches!(claim(Some(&config)), Claim::AlreadyRunning));
        server.join().unwrap();
    }
}
