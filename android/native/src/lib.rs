//! JNI bridge between the Android app (`dev.iprodev.yourturn.NativeBridge`)
//! and the YourTURN engine.
//!
//! Every function exchanges plain strings (mostly JSON) so the Kotlin side
//! needs no extra libraries. Functions never panic across the FFI boundary.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use jni::objects::{JClass, JString};
use jni::sys::{jlong, jstring};
use jni::JNIEnv;
use serde_json::{json, Value};
use yourturn::config::{generate_password, Config, GENERATED_PASSWORD_LEN};
use yourturn::controller::{Controller, Status};
use yourturn::info::ServerInfo;
use yourturn::server::{format_bytes, format_duration};
use yourturn::yourfile::{self, RelayMode};
use yourturn::{logging, net};

struct Bridge {
    controller: Controller,
    config_path: PathBuf,
}

static BRIDGE: OnceLock<Bridge> = OnceLock::new();

fn bridge() -> Result<&'static Bridge, String> {
    BRIDGE
        .get()
        .ok_or_else(|| "native library not initialized".to_owned())
}

// ------------------------------------------------------------------ helpers

fn read(env: &mut JNIEnv, s: &JString) -> String {
    env.get_string(s).map(Into::into).unwrap_or_default()
}

fn ret(env: &mut JNIEnv, s: String) -> jstring {
    env.new_string(s)
        .map(|j| j.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

/// Runs `f`, turning a panic into an error string.
fn guard(f: impl FnOnce() -> String) -> String {
    catch_unwind(AssertUnwindSafe(f))
        .unwrap_or_else(|_| json!({ "error": "internal error in the native library" }).to_string())
}

fn load_config(b: &Bridge) -> Config {
    match Config::load_or_repair(&b.config_path) {
        Ok(outcome) => {
            if let Some(w) = outcome.warning {
                log::warn!("{w}");
            }
            outcome.config
        }
        Err(e) => {
            log::warn!("{e:#}; using default settings");
            Config::default()
        }
    }
}

fn parse_config(text: &str) -> Result<Config, Value> {
    serde_json::from_str::<Config>(text)
        .map_err(|e| json!({ "error": format!("invalid settings: {e}"), "field": "" }))
}

fn info_json(info: &ServerInfo) -> Value {
    json!({
        "address": info.address(),
        "turnUrl": info.turn_url(),
        "stunUrl": info.stun_url(),
        "username": info.username,
        "password": info.password,
        "relayIp": info.relay_ip.to_string(),
        "relayIpAuto": info.relay_ip_auto,
        "port": info.port(),
        "iceServers": info.ice_servers_json(),
        "js": info.js_snippet(),
        "summary": info.summary(),
        "lanOnly": net::is_private(&info.relay_ip) || info.relay_ip.is_loopback(),
        "turnUrls": info.turn_urls(),
        "tcpUrl": info.turn_tcp_url(),
        "turnsUrl": info.turns_url(),
        "transports": info.transports(),
        "warning": info.port_forwarding_hint(&net::local_addresses()),
        // This device's addresses on other networks (Wi-Fi next to its own
        // hotspot), served at the same time; null if there are none.
        "alsoOn": (!info.extra_ips.is_empty()).then(|| {
            info.extra_ips
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        }),
    })
}

fn status_json(status: &Status) -> Value {
    match status {
        Status::Stopped => json!({ "state": "stopped" }),
        Status::Starting => json!({ "state": "starting" }),
        Status::Stopping => json!({ "state": "stopping" }),
        Status::Failed(message) => json!({ "state": "failed", "error": message }),
        Status::Running { info, since, stats } => {
            let s = stats.get();
            let uptime = since.elapsed();
            json!({
                "state": "running",
                "info": info_json(info),
                "stats": {
                    "uptime": format_duration(uptime),
                    "uptimeSecs": uptime.as_secs(),
                    "sessions": s.active_allocations,
                    "totalSessions": s.total_allocations,
                    "traffic": format_bytes(s.relayed_bytes),
                    "bytes": s.relayed_bytes,
                },
            })
        }
    }
}

// ---------------------------------------------------------------- functions

/// Must be called once (Application.onCreate) with the app's files dir.
#[no_mangle]
pub extern "system" fn Java_dev_iprodev_yourturn_NativeBridge_init(
    mut env: JNIEnv,
    _this: JClass,
    files_dir: JString,
) {
    let dir = read(&mut env, &files_dir);
    let _ = catch_unwind(|| {
        BRIDGE.get_or_init(|| {
            logging::init(false, false);
            let controller = Controller::new(|| {}).expect("tokio runtime");
            log::info!("YourTURN {} ready.", yourturn::VERSION);
            Bridge {
                controller,
                config_path: PathBuf::from(dir).join("config.toml"),
            }
        });
    });
}

/// Current settings as JSON (created with defaults on first use).
#[no_mangle]
pub extern "system" fn Java_dev_iprodev_yourturn_NativeBridge_loadConfig(
    mut env: JNIEnv,
    _this: JClass,
) -> jstring {
    let out = guard(|| match bridge() {
        Ok(b) => serde_json::to_string(&load_config(b)).unwrap_or_default(),
        Err(e) => json!({ "error": e }).to_string(),
    });
    ret(&mut env, out)
}

/// Validates settings JSON. Returns `{}` or `{"error":…, "field":…}`.
#[no_mangle]
pub extern "system" fn Java_dev_iprodev_yourturn_NativeBridge_validate(
    mut env: JNIEnv,
    _this: JClass,
    config: JString,
) -> jstring {
    let text = read(&mut env, &config);
    let out = guard(|| match parse_config(&text) {
        Ok(cfg) => match cfg.validate() {
            Ok(()) => "{}".to_owned(),
            Err(e) => json!({ "error": e.message, "field": format!("{:?}", e.field) }).to_string(),
        },
        Err(e) => e.to_string(),
    });
    ret(&mut env, out)
}

/// Validates and saves settings JSON. Returns `{}` or an error object.
#[no_mangle]
pub extern "system" fn Java_dev_iprodev_yourturn_NativeBridge_saveConfig(
    mut env: JNIEnv,
    _this: JClass,
    config: JString,
) -> jstring {
    let text = read(&mut env, &config);
    let out = guard(|| {
        let b = match bridge() {
            Ok(b) => b,
            Err(e) => return json!({ "error": e }).to_string(),
        };
        let cfg = match parse_config(&text) {
            Ok(cfg) => cfg,
            Err(e) => return e.to_string(),
        };
        if let Err(e) = cfg.validate() {
            return json!({ "error": e.message, "field": format!("{:?}", e.field) }).to_string();
        }
        match cfg.save(&b.config_path) {
            Ok(()) => "{}".to_owned(),
            Err(e) => json!({ "error": format!("{e:#}"), "field": "" }).to_string(),
        }
    });
    ret(&mut env, out)
}

/// Connection details the given settings would produce.
#[no_mangle]
pub extern "system" fn Java_dev_iprodev_yourturn_NativeBridge_preview(
    mut env: JNIEnv,
    _this: JClass,
    config: JString,
) -> jstring {
    let text = read(&mut env, &config);
    let out = guard(|| match parse_config(&text) {
        Ok(cfg) => match cfg.resolve() {
            Ok(rc) => info_json(&ServerInfo::preview(&rc)).to_string(),
            Err(e) => json!({ "error": e.message }).to_string(),
        },
        Err(e) => e.to_string(),
    });
    ret(&mut env, out)
}

/// Starts the server with the saved settings. Returns "" or an error.
#[no_mangle]
pub extern "system" fn Java_dev_iprodev_yourturn_NativeBridge_start(
    mut env: JNIEnv,
    _this: JClass,
) -> jstring {
    let out = guard(|| {
        let b = match bridge() {
            Ok(b) => b,
            Err(e) => return e,
        };
        match load_config(b).resolve() {
            Ok(rc) => {
                log::info!("Starting TURN server…");
                b.controller.start(rc);
                String::new()
            }
            Err(e) => {
                log::warn!("Cannot start: {e}");
                e.message
            }
        }
    });
    ret(&mut env, out)
}

#[no_mangle]
pub extern "system" fn Java_dev_iprodev_yourturn_NativeBridge_stop(_env: JNIEnv, _this: JClass) {
    let _ = catch_unwind(|| {
        if let Ok(b) = bridge() {
            b.controller.stop();
        }
    });
}

/// `{"state": "stopped|starting|running|stopping|failed", …}`
#[no_mangle]
pub extern "system" fn Java_dev_iprodev_yourturn_NativeBridge_status(
    mut env: JNIEnv,
    _this: JClass,
) -> jstring {
    let out = guard(|| match bridge() {
        Ok(b) => status_json(&b.controller.status()).to_string(),
        Err(e) => json!({ "state": "failed", "error": e }).to_string(),
    });
    ret(&mut env, out)
}

/// Log lines added since `generation` (pass -1 the first time):
/// `{"generation": n, "reset": bool, "lines": [{"time","level","message"}]}`.
/// With `reset` the lines replace the caller's copy, otherwise they are
/// appended to it.
#[no_mangle]
pub extern "system" fn Java_dev_iprodev_yourturn_NativeBridge_logs(
    mut env: JNIEnv,
    _this: JClass,
    since: jlong,
) -> jstring {
    let out = guard(|| {
        let since = u64::try_from(since).unwrap_or(u64::MAX);
        let delta = logging::since(since);
        let lines: Vec<Value> = delta
            .lines
            .iter()
            .map(|l| json!({ "time": l.time, "level": l.level.as_str(), "message": l.message }))
            .collect();
        json!({ "generation": delta.generation, "reset": delta.reset, "lines": lines }).to_string()
    });
    ret(&mut env, out)
}

#[no_mangle]
pub extern "system" fn Java_dev_iprodev_yourturn_NativeBridge_logsText(
    mut env: JNIEnv,
    _this: JClass,
) -> jstring {
    let out = guard(logging::text);
    ret(&mut env, out)
}

#[no_mangle]
pub extern "system" fn Java_dev_iprodev_yourturn_NativeBridge_clearLogs(
    _env: JNIEnv,
    _this: JClass,
) {
    let _ = catch_unwind(logging::clear);
}

/// Blocks up to ~15 s. `{"ip": "…"}` or `{"error": "…"}`.
#[no_mangle]
pub extern "system" fn Java_dev_iprodev_yourturn_NativeBridge_detectPublicIp(
    mut env: JNIEnv,
    _this: JClass,
) -> jstring {
    let out = guard(|| {
        let b = match bridge() {
            Ok(b) => b,
            Err(e) => return json!({ "error": e }).to_string(),
        };
        match b
            .controller
            .detect_public_ip()
            .recv_timeout(Duration::from_secs(15))
        {
            Ok(Ok(ip)) => {
                log::info!("Public IP detected: {ip}");
                json!({ "ip": ip.to_string() }).to_string()
            }
            Ok(Err(e)) => {
                log::warn!("{e}");
                json!({ "error": e }).to_string()
            }
            Err(_) => json!({ "error": "timed out" }).to_string(),
        }
    });
    ret(&mut env, out)
}

/// `{"lanIp": "…"|null, "addresses": [{"ip","interface"}]}`
#[no_mangle]
pub extern "system" fn Java_dev_iprodev_yourturn_NativeBridge_network(
    mut env: JNIEnv,
    _this: JClass,
) -> jstring {
    let out = guard(|| {
        let addresses: Vec<Value> = net::local_addresses()
            .into_iter()
            .map(|a| json!({ "ip": a.ip.to_string(), "interface": a.interface, "virtual": a.is_virtual }))
            .collect();
        json!({
            "lanIp": net::detect_local_ip(false).map(|ip| ip.to_string()),
            "addresses": addresses,
        })
        .to_string()
    });
    ret(&mut env, out)
}

#[no_mangle]
pub extern "system" fn Java_dev_iprodev_yourturn_NativeBridge_generatePassword(
    mut env: JNIEnv,
    _this: JClass,
) -> jstring {
    let out = guard(|| generate_password(GENERATED_PASSWORD_LEN));
    ret(&mut env, out)
}

/// Fresh default settings (new random password) as JSON.
#[no_mangle]
pub extern "system" fn Java_dev_iprodev_yourturn_NativeBridge_defaults(
    mut env: JNIEnv,
    _this: JClass,
) -> jstring {
    let out = guard(|| serde_json::to_string(&Config::default()).unwrap_or_default());
    ret(&mut env, out)
}

/// yourfile.here setup link for the running server:
/// `{"link", "address", "auto", "mode"}`, or `{"error", "off"}`.
/// `mode` and `appUrl` come from the app's current settings.
/// The link contains the password and is never logged.
#[no_mangle]
pub extern "system" fn Java_dev_iprodev_yourturn_NativeBridge_yourfileLink(
    mut env: JNIEnv,
    _this: JClass,
    mode: JString,
    app_url: JString,
) -> jstring {
    let mode = read(&mut env, &mode);
    let app_url = read(&mut env, &app_url);
    let out = guard(|| {
        let b = match bridge() {
            Ok(b) => b,
            Err(e) => return json!({ "error": e, "off": false }).to_string(),
        };
        let Status::Running { info, .. } = b.controller.status() else {
            return json!({ "error": "Turn the server on first.", "off": true }).to_string();
        };
        let mode = RelayMode::parse(&mode).unwrap_or_default();
        let app_url = if app_url.trim().is_empty() {
            yourfile::DEFAULT_APP_URL.to_owned()
        } else {
            app_url
        };
        match yourfile::link_for(&info, &app_url, mode) {
            Ok(link) => json!({
                "link": link,
                "address": info.address(),
                "auto": info.relay_ip_auto,
                "mode": mode.as_str(),
            })
            .to_string(),
            Err(e) => json!({ "error": e.to_string(), "off": false }).to_string(),
        }
    });
    ret(&mut env, out)
}

/// QR code modules for `text`: `{"size": n, "modules": "0110…"}` (row by
/// row, 1 = dark, no quiet zone) or `{}` if the text does not fit.
#[no_mangle]
pub extern "system" fn Java_dev_iprodev_yourturn_NativeBridge_qr(
    mut env: JNIEnv,
    _this: JClass,
    text: JString,
) -> jstring {
    let text = read(&mut env, &text);
    let out = guard(|| match yourfile::qr_modules(&text) {
        Some((size, dark)) => {
            let modules: String = dark.iter().map(|&d| if d { '1' } else { '0' }).collect();
            json!({ "size": size, "modules": modules }).to_string()
        }
        None => "{}".to_owned(),
    });
    ret(&mut env, out)
}
