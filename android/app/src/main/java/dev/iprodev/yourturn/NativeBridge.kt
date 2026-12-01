package dev.iprodev.yourturn

/**
 * Calls into the Rust TURN engine (android/native). All data is exchanged as
 * strings, mostly JSON. Functions are cheap unless noted otherwise.
 */
object NativeBridge {
    init {
        System.loadLibrary("yourturn_android")
    }

    /** Must be called once before anything else (done in [YourTurnApp]). */
    external fun init(filesDir: String)

    /** Saved settings as JSON. */
    external fun loadConfig(): String

    /** `{}` when valid, otherwise `{"error": …, "field": …}`. */
    external fun validate(config: String): String

    /** Validates and saves. `{}` or an error object. */
    external fun saveConfig(config: String): String

    /** Connection details for the given settings, or `{"error": …}`. */
    external fun preview(config: String): String

    /** Starts with the saved settings. "" on success, otherwise the error. */
    external fun start(): String

    external fun stop()

    /** `{"state": "stopped|starting|running|stopping|failed", "info": …, "stats": …}` */
    external fun status(): String

    /** Log lines if they changed since [generation]. */
    external fun logs(generation: Long): String

    external fun logsText(): String

    external fun clearLogs()

    /** Slow (network): `{"ip": …}` or `{"error": …}`. Call off the main thread. */
    external fun detectPublicIp(): String

    /** `{"lanIp": …, "addresses": [{"ip", "interface"}]}` */
    external fun network(): String

    external fun generatePassword(): String

    /** Default settings with a fresh random password. */
    external fun defaults(): String

    /**
     * yourfile.here setup link for the running server and [mode]
     * (alongside|instead|always): `{"link", "address", "auto", "mode"}` or
     * `{"error", "off"}`. The link contains the password.
     */
    external fun yourfileLink(mode: String): String

    /** QR modules of [text]: `{"size": n, "modules": "0110…"}`, 1 = dark. */
    external fun qr(text: String): String
}
