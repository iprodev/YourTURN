# راهنمای فارسی YourTURN

YourTURN یک سرور TURN/STUN مستقل برای WebRTC است: یک فایل اجرایی کوچک که با دابل‌کلیک یک برنامهٔ گرافیکی ساده باز می‌کند و از ترمینال هم به‌عنوان ابزار خط فرمان (CLI) کار می‌کند. کاربر نهایی به هیچ نصب، کتابخانه یا تنظیم اضافه‌ای نیاز ندارد.

این راهنما توضیح می‌دهد پروژه را چطور **بسازید**، چطور **تست کنید** و چطور **نسخهٔ جدید منتشر کنید**.

---

## ۱. پیش‌نیازها

فقط برای توسعه‌دهنده (کاربر نهایی به هیچ‌کدام نیاز ندارد):

| ابزار | توضیح |
|---|---|
| Rust نسخهٔ 1.95 یا جدیدتر | نصب از [rustup.rs](https://rustup.rs) |
| Git | برای کلون و انتشار نسخه |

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

```sh
sudo apt install musl-tools
rustup target add x86_64-unknown-linux-musl
cargo build --release --no-default-features --target x86_64-unknown-linux-musl
```

> در ویندوز، فایل `.cargo/config.toml` باعث می‌شود کتابخانهٔ C به‌صورت استاتیک لینک شود؛ پس فایل exe روی ویندوز تازه‌نصب‌شده هم بدون Visual C++ Redistributable اجرا می‌شود. آیکون و اطلاعات نسخه هم با `build.rs` داخل exe قرار می‌گیرد.

---

## ۳. اجرا

### برنامهٔ گرافیکی

```sh
cargo run --release
```

یا فایل ساخته‌شده را دابل‌کلیک کنید. دکمهٔ **Turn ON** سرور را روشن می‌کند و اطلاعات اتصال (آدرس TURN و STUN، نام کاربری، رمز، JSON مربوط به `iceServers` و کد جاوااسکریپت) با یک کلیک کپی می‌شوند. تنظیمات فقط وقتی سرور خاموش است قابل ویرایش‌اند و هنگام روشن کردن ذخیره می‌شوند.

### خط فرمان

```sh
yourturn start                          # اجرای سرور با تنظیمات ذخیره‌شده تا زدن Ctrl+C
yourturn start -p 3479 -u ali -P 1234   # تغییر پورت و اطلاعات ورود برای همین اجرا
yourturn start --public-ip public       # تشخیص IP عمومی (سرور پشت NAT یا روی کلاد)
yourturn info --format json             # فقط آرایهٔ iceServers
yourturn interfaces                     # فهرست IPهای این سیستم
yourturn config path                    # محل فایل تنظیمات
yourturn credentials --secret S --ttl 12h --user ali   # ساخت اطلاعات ورود موقت
yourturn --help                         # راهنمای کامل
```

همهٔ گزینه‌های سرور با متغیر محیطی هم قابل تنظیم‌اند؛ مثلاً `YOURTURN_PORT` و `YOURTURN_PASSWORD`. فهرست کامل در [README](../README.md#using-the-command-line) آمده است.

> **نکتهٔ ویندوز:** `YourTURN.exe` برنامهٔ پنجره‌ای است و ترمینال منتظر پایانش نمی‌ماند. برای ترمینال، اسکریپت و سرویس از `yourturn-cli.exe` استفاده کنید.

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

با هر push به شاخهٔ `main` و هر Pull Request، فایل `.github/workflows/ci.yml` روی ویندوز، لینوکس و macOS اجرا می‌شود: فرمت، Clippy، همهٔ تست‌ها، ساخت release و یک smoke test روی فایل نهایی.

---

## ۵. انتشار نسخهٔ جدید (Release)

فایل `.github/workflows/release.yml` با ساخته شدن هر تگ نسخه (مثل `v0.2.0`) به‌طور خودکار این کارها را انجام می‌دهد:

1. نسخه را از نام تگ می‌خواند. اگر با `Cargo.toml` فرق داشته باشد، هشدار می‌دهد و با نسخهٔ تگ می‌سازد.
2. فایل‌های آمادهٔ اجرا را می‌سازد:

   | فایل | سیستم |
   |---|---|
   | `yourturn-X.Y.Z-windows-x86_64.zip` | ویندوز ۱۰ و ۱۱ (شامل `YourTURN.exe` و `yourturn-cli.exe`) |
   | `yourturn-X.Y.Z-macos-universal.zip` | macOS 11 به بعد، Apple Silicon و Intel (شامل `YourTURN.app`) |
   | `yourturn-X.Y.Z-linux-x86_64.tar.gz` | لینوکس دسکتاپ ۶۴ بیتی (به‌همراه `install.sh`) |
   | `yourturn-X.Y.Z-linux-aarch64.tar.gz` | لینوکس ARM64 |
   | `yourturn-X.Y.Z-linux-x86_64-headless.tar.gz` | سرور لینوکس، بدون GUI، کاملاً استاتیک |
   | `SHA256SUMS.txt` | چک‌سام همهٔ فایل‌ها |

3. اگر Release آن تگ وجود نداشته باشد آن را با یادداشت‌های خودکار می‌سازد و فایل‌ها را به آن پیوست می‌کند.

### روش ۱: از ترمینال (پیشنهادی)

```sh
# ۱. نسخه را در Cargo.toml عوض کنید:  version = "0.2.0"
# ۲. تغییرات را در CHANGELOG.md بنویسید
# ۳. مطمئن شوید همه چیز سالم است:
cargo test --all-targets
cargo clippy --all-targets -- -D warnings

# ۴. commit، تگ و push
git commit -am "Release v0.2.0"
git tag v0.2.0
git push origin main v0.2.0
```

### روش ۲: از سایت گیت‌هاب

1. وارد مخزن شوید و به **Releases ← Draft a new release** بروید.
2. در **Choose a tag** یک تگ جدید مثل `v0.2.0` بنویسید و **Create new tag** را بزنید.
3. عنوان و توضیحات را بنویسید و **Publish release** را بزنید.
4. چند دقیقه بعد فایل‌های همهٔ سیستم‌عامل‌ها خودکار به همان Release اضافه می‌شوند.

### پیگیری و اجرای دوباره

- پیشرفت ساخت در تب **Actions ← Release** دیده می‌شود (حدود ۱۰ تا ۱۵ دقیقه).
- اگر ساخت یک سیستم‌عامل خطا داد، در همان صفحه **Re-run failed jobs** را بزنید.
- برای ساخت دوباره برای یک تگ موجود: **Actions ← Release ← Run workflow** و نام تگ (مثلاً `v0.2.0`) را وارد کنید. فایل‌های قبلی جایگزین می‌شوند.
- برای **ساخت آزمایشی بدون انتشار**: همان **Run workflow** را بدون نوشتن تگ اجرا کنید. فایل‌های همهٔ سیستم‌عامل‌ها ساخته می‌شوند و در پایین صفحهٔ همان اجرا در بخش **Artifacts** قابل دانلودند، ولی هیچ Release ای ساخته نمی‌شود.

> نام تگ باید با `v` شروع شود و شکل `v1.2.3` داشته باشد. نسخه‌های پیش‌انتشار مثل `v1.0.0-beta.1` هم پذیرفته می‌شوند.

---

## ۶. عیب‌یابی

| مشکل | راه‌حل |
|---|---|
| «UDP port 3478 is already in use» | برنامهٔ دیگری (مثلاً coturn) از پورت استفاده می‌کند. آن را ببندید یا در Settings پورت دیگری بگذارید. |
| کلاینت‌های اینترنتی وصل نمی‌شوند | پورت UDP سرور و بازهٔ پورت‌های relay را در روتر forward کنید، **Public IP** را تنظیم کنید (دکمهٔ Detect) و فایروال را باز کنید. |
| ویندوز: هشدار SmartScreen | روی **More info ← Run anyway** بزنید؛ فایل امضای دیجیتال تجاری ندارد. |
| ویندوز: پیام فایروال | گزینهٔ **Allow access** را بزنید تا دستگاه‌های شبکه بتوانند وصل شوند. |
| macOS: «cannot be opened» | روی `YourTURN.app` راست‌کلیک ← **Open** ← **Open**، یا: `xattr -dr com.apple.quarantine /Applications/YourTURN.app` |
| لینوکس: پنجره باز نمی‌شود (مثلاً روی سرور بدون صفحه‌نمایش) | از `yourturn start` یا نسخهٔ headless استفاده کنید. |
| فقط شبکه‌هایی که UDP را کامل بسته‌اند وصل نمی‌شوند | این نسخه فقط TURN روی UDP را پشتیبانی می‌کند؛ TURN روی TCP/TLS هنوز اضافه نشده است. |

برای دیدن جزئیات بیشتر پروتکل: `yourturn start --verbose`

---

## ۷. ساختار پروژه

```
src/main.rs             فایل اجرایی اصلی (در ویندوز پنجره‌ای)
src/bin/yourturn-cli.rs فایل اجرایی کنسولی با همان امکانات
src/app.rs              انتخاب بین GUI و CLI
src/cli.rs              دستورهای خط فرمان (clap)
src/gui/                برنامهٔ گرافیکی (egui/eframe)
src/controller.rs       اجرای سرور در پس‌زمینه برای GUI (بدون هنگ کردن رابط)
src/server.rs           روشن/خاموش کردن سرور TURN و آمار
src/auth.rs             احراز هویت ثابت و موقت
src/config.rs           تنظیمات، اعتبارسنجی و ذخیره
src/net.rs              تشخیص IP شبکهٔ محلی و IP عمومی
src/info.rs             آدرس‌های اتصال، JSON و کد جاوااسکریپت
src/logging.rs          لاگ برای GUI و CLI
tests/server.rs         تست‌های end-to-end
packaging/              فایل‌های بسته‌بندی macOS و لینوکس
.github/workflows/      CI و انتشار خودکار
```

---

مجوز: MIT — © 2026 Hemin Chawroka Yekshava
