# راهنمای فارسی YourTURN

YourTURN یک سرور TURN/STUN مستقل برای WebRTC است. روی ویندوز، مک و لینوکس یک فایل اجرایی کوچک است که با دابل‌کلیک برنامهٔ گرافیکی را باز می‌کند و از ترمینال هم به‌عنوان ابزار خط فرمان (CLI) کار می‌کند. روی اندروید هم یک اپ است که سرور را با سرویس پس‌زمینه روشن نگه می‌دارد. کاربر نهایی به هیچ نصب، کتابخانه یا تنظیم اضافه‌ای نیاز ندارد.

این راهنما توضیح می‌دهد پروژه را چطور **بسازید**، چطور **تست کنید** و چطور **نسخهٔ جدید منتشر کنید**.

---

## ۱. پیش‌نیازها

فقط برای توسعه‌دهنده (کاربر نهایی به هیچ‌کدام نیاز ندارد):

| ابزار | توضیح |
|---|---|
| Rust نسخهٔ 1.95 یا جدیدتر | نصب از [rustup.rs](https://rustup.rs) |
| Git | برای کلون و انتشار نسخه |
| فقط برای اندروید: JDK 17 یا جدیدتر (21 پیشنهادی)، Android SDK و NDK | ساده‌ترین راه نصب Android Studio است |
| فقط برای اندروید: targetهای اندروید Rust و cargo-ndk | دستورهایش در بخش «ساخت اپ اندروید» آمده |

روی هیچ سیستم‌عاملی کتابخانهٔ سیستمی اضافه لازم نیست؛ همهٔ وابستگی‌ها از crates.io دانلود و کامپایل می‌شوند.

برای به‌روز کردن Rust:

```sh
rustup update stable
```

---

## ۲. ساخت (Build)

```sh
git clone https://github.com/iprodev/YourTURN.git
cd YourTURN

# نسخهٔ کامل (برنامهٔ گرافیکی + CLI)
cargo build --release
```

خروجی‌ها در `target/release/` ساخته می‌شوند:

| فایل | کاربرد |
|---|---|
| `yourturn` (در ویندوز `yourturn.exe`) | فایل اصلی؛ با دابل‌کلیک برنامهٔ گرافیکی باز می‌شود، با دستور (مثل `start`) مثل CLI کار می‌کند |
| `yourturn-cli` (در ویندوز `yourturn-cli.exe`) | همان امکانات، ولی همیشه برنامهٔ کنسولی؛ مخصوص اسکریپت، سرویس و ترمینال ویندوز |

### نسخهٔ بدون رابط گرافیکی (برای سرور)

```sh
cargo build --release --no-default-features
```

این نسخه هیچ وابستگی گرافیکی ندارد و برای سرورهای لینوکسی، Docker و Raspberry Pi مناسب است.

### نسخهٔ کاملاً استاتیک لینوکس (بدون وابستگی به glibc)

فایل‌های خط فرمان لینوکس در Release با [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild) ساخته می‌شوند. با آن از هر سیستمی می‌شود برای هر سه معماری ساخت:

```sh
pip install cargo-zigbuild ziglang
rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl armv7-unknown-linux-musleabihf
cargo zigbuild --release --no-default-features --target x86_64-unknown-linux-musl        # amd64
cargo zigbuild --release --no-default-features --target aarch64-unknown-linux-musl       # arm64
cargo zigbuild --release --no-default-features --target armv7-unknown-linux-musleabihf   # armv7
```

خروجی در `target/<target>/release/yourturn` است: یک فایل اجرایی تنها که روی هر توزیع لینوکسی اجرا می‌شود.

> در ویندوز، فایل `.cargo/config.toml` باعث می‌شود کتابخانهٔ C به‌صورت استاتیک لینک شود؛ پس فایل exe روی ویندوز تازه‌نصب‌شده هم بدون Visual C++ Redistributable اجرا می‌شود. آیکون و اطلاعات نسخه هم با `build.rs` داخل exe قرار می‌گیرد.

---

## ۳. اجرا

### برنامهٔ گرافیکی

```sh
cargo run --release
```

یا فایل ساخته‌شده را دابل‌کلیک کنید. دکمهٔ گرد بزرگ سرور را روشن و خاموش می‌کند. زیرش زمان روشن بودن، تعداد جلسه‌های فعال و حجم ترافیک دیده می‌شود. اطلاعات اتصال (آدرس TURN و STUN، نام کاربری، رمز، JSON مربوط به `iceServers` و کد جاوااسکریپت) با یک کلیک کپی می‌شوند. از نوار پایین بین **Home**، **Settings** و **Logs** جابه‌جا می‌شوید. تنظیمات فقط وقتی سرور خاموش است قابل ویرایش‌اند و خودکار ذخیره می‌شوند. ظاهر برنامه از حالت روشن/تیرهٔ سیستم پیروی می‌کند.

- **بستن پنجره، سرور را خاموش نمی‌کند.** در ویندوز و macOS پنجره به tray (نوار منوی macOS) می‌رود. با کلیک روی آیکون tray دوباره باز می‌شود و منوی آن گزینه‌های *Turn on/off* و *Quit YourTURN* را دارد. در لینوکس پنجره minimize می‌شود، چون همهٔ دسکتاپ‌ها آیکون tray نشان نمی‌دهند. هر جا نشان بدهند (KDE و بیشتر دسکتاپ‌ها؛ GNOME با افزونهٔ AppIndicator)، همان منو آنجا هم هست.
- اگر برنامه را دوباره باز کنید، به‌جای پنجرهٔ دوم، همان پنجرهٔ در حال اجرا جلو می‌آید.
- این رفتار در **Settings ← This app** خاموش می‌شود. وقتی سرور خاموش است، بستن پنجره همیشه برنامه را می‌بندد.
- **تغییر شبکه:** اگر آدرس خودکار تشخیص داده شده باشد و شبکه عوض شود (Wi-Fi دیگر، آدرس جدید از DHCP)، سرور خودش روی آدرس جدید دوباره روشن می‌شود. `yourturn start` هم همین کار را می‌کند.
- **VPN:** با VPN روشن، آدرس شبکهٔ محلی (Wi-Fi یا Ethernet) اعلام می‌شود، نه آدرس VPN.

### خط فرمان

```sh
yourturn start                          # اجرای سرور با تنظیمات ذخیره‌شده تا زدن Ctrl+C
yourturn start -p 3479 -u ali -P 1234   # تغییر پورت و اطلاعات ورود برای همین اجرا
yourturn start --public-ip public       # تشخیص IP عمومی (سرور پشت NAT یا روی کلاد)
yourturn start --tcp off                # فقط UDP (TCP به‌طور پیش‌فرض روشن است)
yourturn start --tls-cert fullchain.pem --tls-key privkey.pem --domain turn.example.com
yourturn info --format json             # فقط آرایهٔ iceServers
yourturn interfaces                     # فهرست IPهای این سیستم
yourturn config path                    # محل فایل تنظیمات
yourturn credentials --secret S --ttl 12h --user ali   # ساخت اطلاعات ورود موقت
yourturn --help                         # راهنمای کامل
```

همهٔ گزینه‌های سرور با متغیر محیطی هم قابل تنظیم‌اند؛ مثلاً `YOURTURN_PORT`، `YOURTURN_PASSWORD`، `YOURTURN_TCP` و `YOURTURN_TLS_CERT`. فهرست کامل در [README](../README.md#using-the-command-line) آمده است.

### TCP و TLS (برای شبکه‌هایی که UDP را می‌بندند)

- **TCP** به‌طور پیش‌فرض روی همان پورت (3478) روشن است و آدرسش (`turn:…?transport=tcp`) در اطلاعات اتصال و لینک yourfile.here می‌آید. در Settings با گزینهٔ **Also over TCP** خاموش و روشن می‌شود.
- **TLS** (‏`turns:`) شبیه ترافیک HTTPS است و از شبکه‌هایی که فقط HTTPS را عبور می‌دهند رد می‌شود، مخصوصاً روی پورت 443. مرورگرها گواهی را بررسی می‌کنند، پس یک دامنه که به سرور اشاره کند و یک گواهی معتبر برای آن لازم است، مثلاً از Let's Encrypt:

```sh
sudo certbot certonly --standalone -d turn.example.com
yourturn start --tls-cert /etc/letsencrypt/live/turn.example.com/fullchain.pem \
               --tls-key  /etc/letsencrypt/live/turn.example.com/privkey.pem \
               --domain turn.example.com --tls-port 443
```

در برنامهٔ گرافیکی همین‌ها در **Settings ← TURN over TLS** هستند. گواهی self-signed را مرورگرها قبول نمی‌کنند. پورت‌های زیر 1024 در لینوکس و macOS دسترسی root می‌خواهند (یا `sudo setcap cap_net_bind_service=+ep ./yourturn`). بعد از تمدید گواهی، سرور را یک بار خاموش و روشن کنید. در اندروید فقط TCP هست، نه TLS.

> **نکتهٔ ویندوز:** `YourTURN.exe` برنامهٔ پنجره‌ای است و ترمینال منتظر پایانش نمی‌ماند. برای ترمینال، اسکریپت و سرویس از `yourturn-cli.exe` استفاده کنید.

### نصب مستقیم روی سرور لینوکس

نسخهٔ خط فرمان لینوکس یک فایل اجرایی استاتیک است (بدون GUI و بدون نیاز به هیچ کتابخانه‌ای) و مستقیم از Release دانلود می‌شود، بدون zip یا tar:

```sh
# amd64 (x86_64):  yourturn-linux-amd64
# arm64 (aarch64): yourturn-linux-arm64
# armv7 (۳۲ بیتی): yourturn-linux-armv7
curl -Lo yourturn https://github.com/iprodev/YourTURN/releases/latest/download/yourturn-linux-amd64
chmod +x yourturn
./yourturn start --public-ip public
```

معماری سیستم را `uname -m` نشان می‌دهد: `x86_64` یعنی amd64، ‏`aarch64` یعنی arm64 و `armv7l` یعنی armv7. برای نصب برای همهٔ کاربران: `sudo install yourturn /usr/local/bin/`.

### نصب به‌صورت سرویس (systemd)

یک دستور، برنامهٔ مناسب پردازنده را دانلود و به‌صورت سرویسی نصب می‌کند که با روشن شدن سرور بالا می‌آید:

```sh
curl -fsSL https://github.com/iprodev/YourTURN/releases/latest/download/install-service.sh | sudo sh
```

- کاربر سرویس: `yourturn` (بدون دسترسی root؛ پورت‌های زیر 1024 را هم می‌تواند باز کند).
- تنظیمات: `/var/lib/yourturn/yourturn.toml` (در اولین اجرا با رمز تصادفی ساخته می‌شود).
- لاگ: هر روز یک فایل در `/var/log/yourturn/` (۱۴ روز نگه داشته می‌شود) و هم‌زمان در `journalctl -u yourturn`.
- گزینه‌ها: فایل `/etc/default/yourturn` به‌شکل متغیر محیطی، مثلاً `YOURTURN_PUBLIC_IP=public` روی سرور ابری؛ بعد `sudo systemctl restart yourturn`.

```sh
sudo -u yourturn YOURTURN_CONFIG=/var/lib/yourturn/yourturn.toml yourturn info   # آدرس و رمز
sudo sh install-service.sh --uninstall                                         # حذف (تنظیمات می‌ماند)
```

اگر سرور به گیت‌هاب دسترسی ندارد، `install-service.sh` و فایل برنامه را روی آن کپی کنید و بزنید: `sudo sh install-service.sh ./yourturn-linux-amd64`.

### Docker

image فقط همان فایل اجرایی استاتیک است (amd64، arm64 و armv7):

```sh
docker run -d --name yourturn --restart unless-stopped --network host \
  -v yourturn:/data -e YOURTURN_PUBLIC_IP=public ghcr.io/iprodev/yourturn
docker logs yourturn        # آدرس، نام کاربری و رمز
```

`--network host` ساده‌ترین راه است، چون relay پورت‌های UDP زیادی لازم دارد. بدون آن باید پورت‌ها را خودتان منتشر کنید و آدرس بیرونی سرور را بدهید:

```sh
docker run -d --name yourturn --restart unless-stopped \
  -p 3478:3478/udp -p 3478:3478/tcp -p 49160-49200:49160-49200/udp \
  -e YOURTURN_PUBLIC_IP=203.0.113.10 -e YOURTURN_RELAY_PORTS=49160-49200 \
  -v yourturn:/data ghcr.io/iprodev/yourturn
```

تنظیمات در `/data/yourturn.toml` ذخیره می‌شود.

### چند کاربر، نشست‌ها و API

**چند کاربر.** کنار نام کاربری و رمز اصلی می‌توانید برای هر دستگاه یا هر نفر یک کاربر جدا بسازید. با حذف یک کاربر فقط همان دستگاه دسترسی‌اش را از دست می‌دهد و رمز بقیه عوض نمی‌شود.

- در برنامه: **Settings ← Authentication ← More users** (سرور باید خاموش باشد).
- در خط فرمان: `yourturn start --user phone:pw1 --user laptop:pw2` (فهرست ذخیره‌شده را جایگزین می‌کند؛ `--user none` خالی‌اش می‌کند).
- در فایل تنظیمات:

```toml
[[users]]
name = "phone"
password = "…"
```

**نشست‌ها.** در صفحهٔ Home برنامهٔ دسکتاپ، کارت **Sessions** دستگاه‌هایی را که همین الان از relay استفاده می‌کنند نشان می‌دهد (کاربر، آدرس، مدت و ترافیک) با دکمهٔ **Disconnect**. قطع کردن، دستگاه را بیرون نگه نمی‌دارد و می‌تواند دوباره وصل شود؛ برای بستن دسترسی، کاربرش را حذف یا رمز را عوض کنید.

**API محلی** (برای سرور). به‌طور پیش‌فرض خاموش است:

```sh
yourturn start --api 127.0.0.1:3480
yourturn sessions            # چه کسی وصل است
yourturn disconnect 3        # پایان دادن به نشست شمارهٔ ۳
curl http://127.0.0.1:3480/metrics   # شمارنده‌ها برای Prometheus
```

آدرس‌ها: `GET /status`، ‏`GET /sessions`، ‏`POST /sessions/<id>/disconnect` و `GET /metrics`. روی `127.0.0.1` توکن لازم نیست؛ روی هر آدرس دیگری `--api-token` اجباری است (`Authorization: Bearer <token>`). API هیچ‌وقت رمز را نشان نمی‌دهد و درخواست صفحه‌های وب را رد می‌کند.

### relay به کجا اجازه دارد بفرستد (`lan_peers`)

هر کس رمز را داشته باشد می‌تواند از طریق relay بستهٔ UDP بفرستد. برای اینکه این راهی به داخل شبکهٔ خودتان نشود:

- **auto** (پیش‌فرض): اگر آدرس relay محلی است (شبکهٔ خانگی)، به دستگاه‌های محلی می‌رسد. اگر آدرس relay عمومی است، فقط به اینترنت می‌رسد، نه به `192.168.x.x` و `10.x.x.x` و مانند آن.
- **allow**: از relay عمومی هم به شبکهٔ محلی می‌رسد. فقط وقتی لازم است که دستگاهی در شبکهٔ خودِ سرور بدون استفاده از relay در اتصال شرکت کند.
- **deny**: هیچ‌وقت.

خودِ این کامپیوتر (`127.0.0.1`)، آدرس‌های link-local و multicast هیچ‌وقت در دسترس نیستند. دو دستگاهی که هر دو از همین سرور استفاده می‌کنند همیشه به هم می‌رسند، چون بسته‌هایشان داخل خود سرور دست‌به‌دست می‌شود و به روتر نمی‌رود.

تنظیم: **Settings ← Network ← Reach devices on a local network**، یا `--lan-peers`، یا `lan_peers` در فایل تنظیمات.

### محافظت در برابر اتصال‌های بیکار

- اتصال TCP یا TLS که نشست relay ندارد، اگر ۲۰ ثانیه پیام کاملی نفرستد بسته می‌شود، و در هر حال اگر تا ۶۰ ثانیه نشست نگیرد.
- هر آدرس IP حداکثر ۱۶ اتصالِ بدون نشست هم‌زمان دارد. اتصال‌هایی که نشست دارند شمرده نمی‌شوند، پس تعداد کاربران پشت یک IP مشترک محدود نمی‌شود.
- با بسته شدن اتصال TCP، نشست آن هم فوراً تمام و پورت relay آزاد می‌شود.
- متنی که از شبکه می‌آید (مثل نام کاربری) نمی‌تواند خط جعلی در لاگ بسازد، و سیل پیام‌های تکراری شمرده می‌شود نه نوشته.

---

## ۳-ب. ساخت اپ اندروید

اپ اندروید از همان موتور Rust استفاده می‌کند. موتور به یک کتابخانهٔ native (`libyourturn_android.so`) کامپایل می‌شود و رابط کاربری با Kotlin و Jetpack Compose نوشته شده است.

### پیش‌نیازها (یک بار)

```sh
# targetهای اندروید برای Rust
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android

# ابزار ساخت کتابخانهٔ اندروید
cargo install cargo-ndk
```

Android SDK و NDK را از Android Studio نصب کنید (**SDK Manager ← SDK Tools ← NDK**). اگر از خط فرمان کار می‌کنید، متغیر `ANDROID_HOME` باید به پوشهٔ SDK اشاره کند.

### ساخت

```sh
cd android
./gradlew assembleDebug        # ویندوز: gradlew.bat assembleDebug
```

Gradle خودش اول موتور Rust را برای سه معماری (arm64-v8a، armeabi-v7a، x86_64) می‌سازد و بعد APK را. خروجی:

```
android/app/build/outputs/apk/debug/app-universal-debug.apk      همهٔ معماری‌ها
android/app/build/outputs/apk/debug/app-arm64-v8a-debug.apk     ARM 64 بیتی
android/app/build/outputs/apk/debug/app-armeabi-v7a-debug.apk    ARM 32 بیتی
android/app/build/outputs/apk/debug/app-x86_64-debug.apk         x86_64
```

نصب روی گوشیِ وصل به کامپیوتر:

```sh
adb install -r app/build/outputs/apk/debug/app-universal-debug.apk
```

پوشهٔ `android` را می‌توانید مستقیم در Android Studio باز کنید. اگر کتابخانهٔ Rust تغییری نکرده، با `-PskipRust` ساختش را رد کنید تا Build سریع‌تر شود.

### رفتار اپ روی گوشی

- با روشن کردن سرور یک **سرویس پیش‌زمینه (Foreground Service)** شروع می‌شود و سرور حتی با صفحهٔ خاموش یا بسته بودن اپ هم روشن می‌ماند. یک اعلان ثابت آدرس، تعداد جلسه‌ها و ترافیک را نشان می‌دهد و دکمهٔ **Turn off** دارد.
- اگر IP گوشی عوض شود (مثلاً بعد از وصل شدن دوبارهٔ Wi-Fi یا روشن کردن هات‌اسپات)، سرور بدون خاموش و روشن شدن آدرس جدید را اعلام می‌کند، مگر اینکه در تنظیمات IP ثابت گذاشته باشید. با VPN روشن هم آدرس Wi-Fi اعلام می‌شود، نه آدرس VPN.
- اگر Wi-Fi و هات‌اسپات گوشی هم‌زمان روشن باشند، دستگاه‌های هر دو شبکه سرویس می‌گیرند: هر دستگاه relay را روی آدرس شبکهٔ خودش می‌گیرد و هر دو آدرس در اطلاعات اتصال و لینک yourfile.here هستند.
- چرخاندن گوشی یا عوض شدن تم روشن/تیره، صفحهٔ باز و پنل yourfile.here را نمی‌بندد.
- در **Settings ← Running in the background**:
  - **Start after reboot**: بعد از ری‌استارت گوشی، اگر سرور روشن بوده دوباره روشنش می‌کند.
  - **Allow background use**: از اندروید می‌خواهد بهینه‌سازی باتری را برای YourTURN خاموش کند تا سرور هیچ‌وقت متوقف نشود.
- دستگاه‌های دیگر معمولاً از طریق **Wi-Fi** به گوشی وصل می‌شوند. اینترنت موبایل تقریباً همیشه اتصال‌های ورودی را می‌بندد.

### کلید امضای اپ (برای انتشار)

APK نسخهٔ نهایی باید همیشه با **یک کلید ثابت** امضا شود تا نسخه‌های بعدی بتوانند روی نسخهٔ قبلی نصب شوند. یک بار کلید بسازید و **فایلش را جای امنی نگه دارید** (اگر گم شود، دیگر نمی‌توانید آپدیت منتشر کنید):

```sh
keytool -genkeypair -v -keystore yourturn-release.jks -alias yourturn \
  -keyalg RSA -keysize 4096 -validity 10000
```

بعد در گیت‌هاب: **Settings ← Secrets and variables ← Actions ← New repository secret** و این چهار Secret را بسازید:

| نام Secret | مقدار |
|---|---|
| `ANDROID_KEYSTORE_BASE64` | محتوای فایل به base64: در لینوکس `base64 -w0 yourturn-release.jks`، در مک `base64 -i yourturn-release.jks` |
| `ANDROID_KEYSTORE_PASSWORD` | رمز keystore |
| `ANDROID_KEY_ALIAS` | `yourturn` (همان alias بالا) |
| `ANDROID_KEY_PASSWORD` | رمز کلید (اگر جدا نگذاشتید، همان رمز keystore) |

اگر این Secretها نباشند، APK با یک کلید موقت امضا می‌شود. چنین APKی نصب می‌شود ولی نمی‌تواند نسخهٔ نصب‌شدهٔ قبلی را آپدیت کند و در Actions هم هشدارش را می‌بینید.

برای ساخت نسخهٔ امضاشده روی کامپیوتر خودتان:

```sh
cd android
export ANDROID_KEYSTORE_FILE=/path/to/yourturn-release.jks
export ANDROID_KEYSTORE_PASSWORD=...
export ANDROID_KEY_ALIAS=yourturn
export ANDROID_KEY_PASSWORD=...
./gradlew assembleRelease
# -> app/build/outputs/apk/release/app-{universal,arm64-v8a,armeabi-v7a,x86_64}-release.apk
```

---

## ۳-ج. استفاده با yourfile.here

[yourfile.here](https://yourfile.here) می‌تواند فایل‌ها را از طریق relay خودتان بفرستد. YourTURN یک لینک و QR کد می‌سازد که این تنظیم را با یک اسکن انجام می‌دهد.

### در برنامه (دسکتاپ و اندروید)

1. سرور را روشن کنید و در صفحهٔ Home دکمهٔ **yourfile.here** را بزنید. اگر سرور خاموش باشد، پیام «Turn the server on first.» نمایش داده می‌شود.
2. حالت را انتخاب کنید:
   - **Alongside**: وقتی دستگاه‌ها مستقیم وصل نشوند، yourfile.here از این relay یا relay خودش استفاده می‌کند.
   - **Instead**: وقتی دستگاه‌ها مستقیم وصل نشوند، فقط از این relay استفاده می‌کند و هیچ‌وقت از relay خودش نه.
   - **Always**: همه چیز از این relay می‌گذرد، حتی وقتی اتصال مستقیم ممکن است. دستگاه مقابل آدرس این دستگاه را نمی‌بیند.
3. QR کد را با دستگاه دیگر اسکن کنید، یا با **Copy link** لینک را کپی کنید. در اندروید دکمهٔ **Share** هم هست. yourfile.here آدرس relay را نشان می‌دهد و می‌پرسد «Use this relay on this device?». با زدن **Use it** آن را ذخیره می‌کند و فوراً تست می‌کند. اگر درست کار کند، «It works.» را می‌بینید.

حالت انتخاب‌شده در تنظیمات ذخیره می‌شود.

### نکته‌ها

- لینک همان آدرسی را دارد که سرور اعلام می‌کند و این آدرس در پنل نمایش داده می‌شود. همهٔ روش‌های اتصالِ روشن (UDP، TCP و TLS) در لینک هستند. اگر دستگاه روی دو شبکه باشد، آدرس هر دو در لینک می‌آید (لینک حداکثر چهار آدرس جا دارد).
- اگر چند کاربر ساخته‌اید، در پنل (دسکتاپ) با **Link for** انتخاب کنید لینک برای کدام کاربر باشد؛ در خط فرمان: `yourturn info --format yourfile --for phone`. به هر دستگاه لینک کاربر خودش را بدهید تا بعداً بشود فقط همان یکی را حذف کرد. اگر آدرس روی شبکهٔ اشتباه است (مثلاً Ethernet به‌جای Wi-Fi)، **Public IP** را در Settings عوض کنید.
- **هر کس لینک یا QR کد را داشته باشد می‌تواند از relay شما استفاده کند، چون رمز داخل آن است.** فقط با دستگاه‌های خودتان به اشتراک بگذارید. برای باطل کردن لینک‌های قبلی، رمز را عوض کنید.
- لینک همیشه نام کاربری و رمز ثابت را دارد. اطلاعات ورود موقتِ ساخته‌شده با shared secret در لینک نمی‌آیند، چون منقضی می‌شوند و لینک از کار می‌افتد.
- اگر دستگاهی به relay نرسید، روی کامپیوتر به YourTURN در فایروال اجازه بدهید. روی گوشی، دستگاه دیگر باید روی همان Wi-Fi یا هات‌اسپات باشد.
- روی اندروید، وقتی هات‌اسپات (یا اشتراک اینترنت با USB یا بلوتوث) روشن است، سرور آدرس هات‌اسپات را اعلام می‌کند تا دستگاه‌های وصل به هات‌اسپات به آن برسند.
- اگر نسخهٔ خودمیزبان yourfile.here دارید، آدرسش را در **Settings ← yourfile.here ← App address** بگذارید.

### در خط فرمان (برای سرورهای بدون صفحه‌نمایش)

```sh
yourturn info --format yourfile --qr               # QR کد در ترمینال + لینک
yourturn info --format yourfile --mode always       # فقط لینک (برای اسکریپت)
yourturn info --format yourfile --app-url https://files.example.org
```

QR کد با کاراکترهای نیم‌بلوک یونیکد کشیده می‌شود. اگر ترمینال رنگ را پشتیبانی کند، سیاه روی سفید نمایش داده می‌شود. لینک فقط در خروجی استاندارد چاپ می‌شود و هیچ‌وقت در لاگ نوشته نمی‌شود.

---

## ۴. تست

### تست‌های خودکار

```sh
cargo test --all-targets                        # تست‌های واحد + تست‌های end-to-end
cargo test --all-targets --no-default-features  # همین تست‌ها برای نسخهٔ بدون GUI
```

تست‌های end-to-end در `tests/server.rs` یک سرور واقعی YourTURN بالا می‌آورند و با یک کلاینت واقعی TURN این موارد را بررسی می‌کنند:

- ساخت relay و عبور داده در هر دو جهت (کلاینت ← relay ← peer و برعکس)
- پاسخ به درخواست STUN Binding
- رد شدن رمز اشتباه و کاربر ناشناس
- اطلاعات ورود موقت (shared secret) در کنار کاربر ثابت
- رعایت بازهٔ پورت relay
- ۱۵ بار خاموش/روشن کردن پشت سر هم روی همان پورت، حتی وقتی جلسهٔ relay باز است، و آزاد شدن فوری پورت
- پیام خطای واضح وقتی پورت اشغال است
- کلیک‌های سریع و پشت سر هم روی دکمهٔ ON/OFF از طریق Controller

### بررسی کیفیت کد (همان چیزی که CI اجرا می‌کند)

```sh
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo clippy --all-targets --no-default-features -- -D warnings
```

### تست دستی با مرورگر

1. سرور را روشن کنید.
2. صفحهٔ [Trickle ICE](https://webrtc.github.io/samples/src/content/peerconnection/trickle-ice/) را باز کنید.
3. آدرس TURN (مثل `turn:192.168.1.10:3478?transport=udp`) را با نام کاربری و رمز اضافه کنید.
4. روی **Gather candidates** بزنید. اگر کاندیدی با نوع `relay` دیدید، سرور درست کار می‌کند و در لاگ برنامه هم یک «New relay session» ثبت می‌شود.

### CI

با هر push به شاخهٔ `main` و هر Pull Request، فایل `.github/workflows/ci.yml` روی ویندوز، لینوکس و macOS اجرا می‌شود: فرمت، Clippy، همهٔ تست‌ها، ساخت release و یک smoke test روی فایل نهایی. یک job جدا هم APK اندروید را می‌سازد و در بخش Artifacts همان اجرا می‌گذارد تا بتوانید روی گوشی امتحانش کنید.

---

## ۵. انتشار نسخهٔ جدید (Release)

فایل `.github/workflows/release.yml` با ساخته شدن هر تگ نسخه (مثل `v0.4.0`) به‌طور خودکار این کارها را انجام می‌دهد:

1. نسخه را از نام تگ می‌خواند. اگر با `Cargo.toml` فرق داشته باشد، هشدار می‌دهد و با نسخهٔ تگ می‌سازد.
2. فایل‌های آمادهٔ اجرا را می‌سازد:

   | فایل | سیستم |
   |---|---|
   | `yourturn-windows-amd64.exe` | ویندوز ۱۰ و ۱۱: خودِ برنامه، دانلود و اجرای مستقیم (نام فایل نسخه ندارد تا لینک `latest/download` ثابت بماند) |
   | `yourturn-cli-windows-amd64.exe` | ویندوز: نسخهٔ خط فرمان |
   | `yourturn-X.Y.Z-windows-x86_64.zip` | ویندوز: هر دو برنامه (`YourTURN.exe` و `yourturn-cli.exe`) به‌همراه راهنما |
   | `yourturn-macos-universal.dmg` | macOS 11 به بعد، Apple Silicon و Intel: باز کنید و YourTURN را به Applications بکشید |
   | `yourturn-X.Y.Z-macos-universal.zip` | macOS: همان `YourTURN.app` در zip |
   | `yourturn-X.Y.Z-linux-x86_64.tar.gz` | لینوکس دسکتاپ ۶۴ بیتی (به‌همراه `install.sh`) |
   | `yourturn-X.Y.Z-linux-aarch64.tar.gz` | لینوکس ARM64 |
   | `yourturn-linux-amd64` | خط فرمان لینوکس x86_64: فایل اجرایی استاتیک، بدون GUI (نام فایل نسخه ندارد تا لینک `latest/download` ثابت بماند) |
   | `yourturn-linux-arm64` | خط فرمان لینوکس ARM64 |
   | `yourturn-linux-armv7` | خط فرمان لینوکس ARM 32 بیتی |
   | `install-service.sh` | نصب خط فرمان به‌صورت سرویس systemd |
   | `yourturn-X.Y.Z-android-universal.apk` | اندروید 8.0 به بعد، همهٔ گوشی‌ها (اگر مطمئن نیستید این را نصب کنید) |
   | `yourturn-X.Y.Z-android-arm64-v8a.apk` | اندروید ARM 64 بیتی (بیشتر گوشی‌ها) |
   | `yourturn-X.Y.Z-android-armeabi-v7a.apk` | اندروید ARM 32 بیتی (گوشی‌های قدیمی‌تر) |
   | `yourturn-X.Y.Z-android-x86_64.apk` | اندروید x86_64 (شبیه‌سازها و کروم‌بوک‌ها) |
   | `SHA256SUMS.txt` | چک‌سام همهٔ فایل‌ها |

3. اگر Release آن تگ وجود نداشته باشد آن را با یادداشت‌های خودکار می‌سازد و فایل‌ها را به آن پیوست می‌کند.
4. image داکر را برای amd64، arm64 و armv7 می‌سازد و به `ghcr.io/iprodev/yourturn` می‌فرستد (تگ نسخه و `latest`). بار اول بسته خصوصی ساخته می‌شود؛ یک بار در گیت‌هاب در **Packages ← yourturn ← Package settings** آن را Public کنید.
5. crate را روی crates.io منتشر می‌کند (`cargo install your-turn`). نام crate ‏`your-turn` است چون `yourturn` قبلاً گرفته شده بود؛ نام برنامه همان `yourturn` می‌ماند. این مرحله فقط وقتی اجرا می‌شود که:
   - secret ‏`CARGO_REGISTRY_TOKEN` (توکن crates.io) در **Settings ← Secrets and variables ← Actions** باشد؛ بدون آن بی‌خطا رد می‌شود.
   - نسخهٔ `Cargo.toml` دقیقاً با تگ یکی باشد. نسخهٔ منتشرشده روی crates.io دیگر قابل جایگزینی نیست، پس قبل از تگ زدن نسخه را در `Cargo.toml` درست کنید.

ساخت آزمایشی (بدون تگ) هیچ‌کدام از مرحله‌های ۳ تا ۵ را انجام نمی‌دهد؛ فقط image را می‌سازد و امتحان می‌کند.

### امضای برنامهٔ ویندوز (SignPath Foundation)

برنامه‌های ویندوز فعلاً امضا ندارند و ویندوز «Unknown publisher» نشان می‌دهد. [SignPath Foundation](https://signpath.org/) برای پروژه‌های متن‌باز رایگان امضا می‌کند. سمت مخزن آماده است و تا وقتی تنظیم نشده، هیچ چیزی در release عوض نمی‌شود:

- صفحهٔ **Code signing policy** در [README](../README.md#code-signing-policy) (شرط SignPath).
- مرحلهٔ امضا در `release.yml` که فقط وقتی متغیر `SIGNPATH_ORGANIZATION_ID` تنظیم شده باشد اجرا می‌شود.
- پیکربندی آنچه امضا می‌شود: `packaging/windows/signpath-artifact-configuration.xml`.

کارهایی که خودتان باید انجام دهید:

1. روی حساب GitHub تأیید دومرحله‌ای (2FA) را روشن کنید. SignPath این را برای GitHub و حساب SignPath شرط کرده است.
2. در [signpath.org](https://signpath.org/) دکمهٔ **Apply** را بزنید و فرم را برای مخزن `iprodev/YourTURN` پر کنید. پذیرش با خود آن‌هاست.
3. بعد از پذیرش، در SignPath:
   - trusted build system با نام **GitHub.com** را به سازمان و پروژه وصل کنید و GitHub App مربوط به SignPath را روی مخزن نصب کنید.
   - در پروژه، محتوای `packaging/windows/signpath-artifact-configuration.xml` را به‌عنوان artifact configuration بگذارید.
   - برای CI یک API token بسازید که اجازهٔ ثبت درخواست امضا (submitter) داشته باشد.
4. در گیت‌هاب، **Settings ← Secrets and variables ← Actions**:
   - در تب Secrets: ‏`SIGNPATH_API_TOKEN`
   - در تب Variables: ‏`SIGNPATH_ORGANIZATION_ID` (شناسهٔ سازمان در SignPath). اگر نام پروژه یا سیاست امضا با پیش‌فرض فرق دارد: `SIGNPATH_PROJECT_SLUG` (پیش‌فرض `yourturn`) و `SIGNPATH_SIGNING_POLICY_SLUG` (پیش‌فرض `release-signing`).

از آن به بعد در هر release:

- ساخت ویندوز دو برنامه را به SignPath می‌دهد و **منتظر تأیید دستی شما** می‌ماند (حداکثر ۴ ساعت). لینک درخواست در لاگ همان مرحله است؛ در SignPath آن را Approve کنید.
- بعد از تأیید، برنامه‌های امضاشده در zip و فایل‌های `.exe` مستقیم قرار می‌گیرند. اگر امضا معتبر نباشد ساخت با خطا متوقف می‌شود.
- ساخت آزمایشی (بدون تگ) امضا نمی‌شود.

دو نکته: نام ناشری که ویندوز نشان می‌دهد «SignPath Foundation» است، نه نام شما. و امضا هشدار SmartScreen را فوری حذف نمی‌کند؛ با زیاد شدن دانلودها کم‌کم برداشته می‌شود.

### روش ۱: از ترمینال (پیشنهادی)

نسخهٔ اپ اندروید هم از `Cargo.toml` خوانده می‌شود. پس فقط همین یک جا را عوض کنید (نسخهٔ `android/native/Cargo.toml` را هم برای یکدستی هم‌زمان بالا ببرید).

```sh
# ۱. نسخه را در Cargo.toml عوض کنید:  version = "0.4.0"
# ۲. تغییرات را در CHANGELOG.md بنویسید
# ۳. مطمئن شوید همه چیز سالم است:
cargo test --all-targets
cargo clippy --all-targets -- -D warnings

# ۴. commit، تگ و push
git commit -am "Release v0.4.0"
git tag v0.4.0
git push origin main v0.4.0
```

### روش ۲: از سایت گیت‌هاب

1. وارد مخزن شوید و به **Releases ← Draft a new release** بروید.
2. در **Choose a tag** یک تگ جدید مثل `v0.4.0` بنویسید و **Create new tag** را بزنید.
3. عنوان و توضیحات را بنویسید و **Publish release** را بزنید.
4. چند دقیقه بعد فایل‌های همهٔ سیستم‌عامل‌ها خودکار به همان Release اضافه می‌شوند.

### پیگیری و اجرای دوباره

- پیشرفت ساخت در تب **Actions ← Release** دیده می‌شود (حدود ۱۰ تا ۱۵ دقیقه).
- اگر ساخت یک سیستم‌عامل خطا داد، در همان صفحه **Re-run failed jobs** را بزنید.
- برای ساخت دوباره برای یک تگ موجود: **Actions ← Release ← Run workflow** و نام تگ (مثلاً `v0.3.0`) را وارد کنید. فایل‌های قبلی جایگزین می‌شوند.
- برای **ساخت آزمایشی بدون انتشار**: همان **Run workflow** را بدون نوشتن تگ اجرا کنید. فایل‌های همهٔ سیستم‌عامل‌ها ساخته می‌شوند و در پایین صفحهٔ همان اجرا در بخش **Artifacts** قابل دانلودند، ولی هیچ Release ای ساخته نمی‌شود.

> نام تگ باید با `v` شروع شود و شکل `v1.2.3` داشته باشد. نسخه‌های پیش‌انتشار مثل `v1.0.0-beta.1` هم پذیرفته می‌شوند.

---

## ۶. عیب‌یابی

| مشکل | راه‌حل |
|---|---|
| «UDP/TCP port 3478 is already in use» | برنامهٔ دیگری (مثلاً coturn) از پورت استفاده می‌کند. آن را ببندید یا در Settings پورت دیگری بگذارید. اگر فقط TCP گرفته شده، می‌توانید **Also over TCP** را خاموش کنید. |
| کلاینت‌های اینترنتی وصل نمی‌شوند | پورت UDP و TCP سرور و بازهٔ پورت‌های relay را در روتر forward کنید، **Public IP** را تنظیم کنید (دکمهٔ Detect) و فایروال را باز کنید. اگر IP عمومی تنظیم شده ولی بازهٔ پورت relay نه، برنامه هشدار می‌دهد: بدون بازه، پورت‌های relay تصادفی‌اند و forward نمی‌شوند. |
| «could not read the TLS certificate» | مسیر فایل‌های گواهی و کلید را بررسی کنید (فرمت PEM). کاربری که برنامه را اجرا می‌کند باید اجازهٔ خواندن آن‌ها را داشته باشد. |
| ویندوز: هشدار مرورگر یا SmartScreen | فایل امضای دیجیتال تجاری ندارد. در مرورگر **Keep** و در SmartScreen روی **More info ← Run anyway** بزنید. |
| ویندوز: پیام فایروال | گزینهٔ **Allow access** را بزنید تا دستگاه‌های شبکه بتوانند وصل شوند. |
| macOS: برنامه باز نمی‌شود («cannot be opened» یا «Not Opened») | برنامه notarize نشده است. یک بار سعی کنید بازش کنید، بعد به **System Settings ← Privacy & Security** بروید و کنار YourTURN روی **Open Anyway** بزنید. در macOS 14 و قبل‌تر: راست‌کلیک روی `YourTURN.app` ← **Open** ← **Open**. یا در Terminal: `xattr -dr com.apple.quarantine /Applications/YourTURN.app` |
| لینوکس: پنجره باز نمی‌شود (مثلاً روی سرور بدون صفحه‌نمایش) | از `yourturn start` یا فایل خط فرمان (`yourturn-linux-amd64` و…) استفاده کنید. |
| اندروید: «App not installed» هنگام آپدیت | APK جدید با کلید دیگری امضا شده. Secretهای امضا را تنظیم کنید (بخش ۳-ب) یا نسخهٔ قبلی را حذف و دوباره نصب کنید. |
| اندروید: سرور بعد از مدتی در پس‌زمینه قطع می‌شود | در Settings دکمهٔ **Allow background use** را بزنید. بعضی گوشی‌ها (شیائومی، هواوی، سامسونگ) تنظیم «اجرای خودکار/مدیریت باتری» جدا هم دارند. |
| اندروید: از اینترنت موبایل وصل نمی‌شود | اپراتورها معمولاً اتصال ورودی را می‌بندند (CGNAT). روی Wi-Fi استفاده کنید. |
| اتصال TCP بعد از حدود ۲۰ ثانیه بسته می‌شود | عمداً است: اتصالی که نشست relay ندارد و پیامی نمی‌فرستد نگه داشته نمی‌شود. کلاینت واقعی بلافاصله بعد از اتصال نشست می‌گیرد. |
| لاگ: «Refused a TCP connection … already has 16 connections that don't use the relay» | یک آدرس تعداد زیادی اتصال بیکار باز کرده. بقیهٔ آدرس‌ها و UDP سرویس می‌گیرند؛ کاری لازم نیست. |
| لاگ: «Not relaying between … a local-network address» | relay آدرس عمومی دارد و مقصد در شبکهٔ محلی است. هنگام برقراری اتصال WebRTC عادی است. اگر واقعاً باید دستگاهی در شبکهٔ خودِ سرور از طریق relay در دسترس باشد، `lan_peers` را روی `allow` بگذارید. |
| «the API is off» هنگام `yourturn sessions` | سرور را با `--api 127.0.0.1:3480` اجرا کنید یا `api_listen` را در فایل تنظیمات بگذارید. |
| شبکه‌هایی که UDP را کامل بسته‌اند | TCP به‌طور پیش‌فرض روشن است. اگر فقط HTTPS عبور می‌کند، TURN over TLS را با یک دامنه و گواهی معتبر روی پورت 443 راه بیندازید. |
| بعد از بستن پنجره، برنامه هنوز اجراست | عمداً است: سرور روشن می‌ماند. از آیکون tray گزینهٔ **Quit YourTURN** را بزنید، یا سرور را خاموش کنید و پنجره را ببندید. |

برای دیدن جزئیات بیشتر پروتکل: `yourturn start --verbose`

---

## ۷. ساختار پروژه

```
src/main.rs             فایل اجرایی اصلی (در ویندوز پنجره‌ای)
src/bin/yourturn-cli.rs فایل اجرایی کنسولی با همان امکانات
src/app.rs              انتخاب بین GUI و CLI
src/cli.rs              دستورهای خط فرمان (clap)
src/gui/                برنامهٔ گرافیکی (egui/eframe): صفحه‌ها، تم، ویجت‌ها و آیکون tray
src/controller.rs       اجرای سرور برای GUI و اندروید و دنبال کردن تغییر شبکه
src/server.rs           روشن/خاموش کردن سرور TURN و شنونده‌ها
src/relay.rs            سوکت‌های relay و نشست‌ها: شمارنده‌ها، مقصدهای مجاز، قطع کردن
src/stream.rs           TURN روی TCP و TLS و محدودیت اتصال‌ها
src/api.rs              API محلی: نشست‌ها، قطع کردن، متریک Prometheus
src/auth.rs             احراز هویت ثابت و موقت
src/config.rs           تنظیمات، اعتبارسنجی و ذخیره
src/net.rs              تشخیص IP شبکهٔ محلی و IP عمومی
src/info.rs             آدرس‌های اتصال، JSON و کد جاوااسکریپت
src/yourfile.rs         لینک و QR کد تنظیم yourfile.here
src/logging.rs          لاگ برای GUI و CLI و فایل روزانه برای سرور
tests/server.rs         تست‌های end-to-end (UDP، TCP، TLS، نشست‌ها، کاربران، API، تغییر شبکه)
android/native/         پل JNI به زبان Rust برای اندروید
android/app/            اپ اندروید (Kotlin + Jetpack Compose) و سرویس پس‌زمینه
assets/                 آیکون (SVG، PNG، ICO، ICNS) و فونت Inter
packaging/              فایل‌های بسته‌بندی macOS و لینوکس و نصب‌کنندهٔ سرویس
Dockerfile              image داکر نسخهٔ خط فرمان
.github/workflows/      CI و انتشار خودکار
```

---

مجوز: MIT — © 2026 Hemin Chawroka Yekshava
