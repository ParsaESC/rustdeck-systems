//! Command line entry point. Mutations share the GUI's writer lock and read-back.
#![forbid(unsafe_code)]

use application::Engine;
use clap::{Args, Parser, Subcommand};
use deck_windows::{Output, WindowsProvider};
use domain::{DraftChange, Profile, Run, Setting, SettingsProvider};
use serde_json::{Value, json};
use std::io::{self, IsTerminal, Write};

#[derive(Parser, Debug)]
#[command(
    name = "rustdeck",
    version,
    about = "Review Windows settings locally. Changes require --apply."
)]
struct Options {
    #[command(subcommand)]
    cmd: Command,
    /// Write one structured JSON value to stdout.
    #[arg(long, global = true)]
    json: bool,
    /// Show Persian catalog names, paths and messages.
    #[arg(long, global = true)]
    fa: bool,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// List directly editable settings and input types without reading this computer.
    Controls,
    /// Search local English and Persian settings. Never reads hardware.
    Search { query: String },
    /// Read a live value by ID.
    Get {
        id: String,
        /// Exact endpoint ID from outputs. Defaults to the current multimedia output.
        #[arg(long)]
        output: Option<String>,
    },
    /// List connected audio outputs and their exact endpoint IDs.
    Outputs,
    /// Review one change. Enter true/false for a switch or page for full-page scrolling.
    Set {
        id: String,
        value: String,
        /// Exact endpoint ID from outputs. Defaults to the current multimedia output.
        #[arg(long)]
        output: Option<String>,
        #[command(flatten)]
        mode: Mode,
    },
    /// List profiles and review a saved profile or a built-in template.
    Profile {
        #[command(subcommand)]
        command: ProfileCommand,
    },
    /// List local runs, newest first.
    History,
    /// Review restoring verified changes that are still safe to undo.
    Undo {
        run_id: String,
        #[command(flatten)]
        mode: Mode,
    },
    /// Ask Windows to open a catalog route, for example devices/mouse.
    Open { route: String },
}

#[derive(Args, Debug)]
struct Mode {
    /// Only read and review (the default).
    #[arg(long, conflicts_with = "apply")]
    dry_run: bool,
    /// Write after a fresh conflict check. Audio risks require interactive confirmation.
    #[arg(long)]
    apply: bool,
}
#[derive(Subcommand, Debug)]
enum ProfileCommand {
    List,
    Apply {
        name: String,
        /// Map a portable output for this run, e.g. --map "output:1=DEVICE_ID".
        #[arg(long = "map", value_name = "REFERENCE=ID")]
        mappings: Vec<String>,
        #[command(flatten)]
        mode: Mode,
    },
}

/// Typed CLI failure: the exit code travels with the error instead of being
/// re-derived from message text at print time. `data` carries the result
/// payload when one exists despite the failure (for example a completed
/// apply whose stdout write failed), so the JSON envelope can include it.
#[derive(Debug)]
struct CliError {
    code: i32,
    message: String,
    data: Value,
}

impl CliError {
    fn new(code: i32, message: String) -> Self {
        Self {
            code,
            message,
            data: Value::Null,
        }
    }

    fn with_data(code: i32, message: String, data: Value) -> Self {
        Self {
            code,
            message,
            data,
        }
    }
}

/// Internal layers (domain, application, storage) prefix their messages
/// with a trusted code: 2 usage, 3 unavailable, 4 conflict, 5 partial
/// write. Parse that prefix once, here at the boundary.
impl From<String> for CliError {
    fn from(message: String) -> Self {
        let code = message
            .split_once(':')
            .and_then(|(c, _)| c.parse::<i32>().ok())
            .filter(|c| matches!(c, 1..=5))
            .unwrap_or(1);
        Self::new(code, message)
    }
}

impl From<&str> for CliError {
    fn from(message: &str) -> Self {
        Self::from(message.to_owned())
    }
}

/// A provider error is not trusted to claim a partial or uncertain outcome
/// (code 5); that is decided from verified run states. Normalize a
/// provider-supplied "5:" prefix to unavailable, mirroring the application
/// layer, before it becomes a CliError.
fn provider_error(error: String) -> CliError {
    match error.strip_prefix("5:") {
        Some(rest) => CliError::new(3, format!("3:{rest}")),
        None => CliError::from(error),
    }
}

/// Persian (۰-۹) and Arabic-Indic (٠-٩) digits typed by the user mean the
/// same numbers as ASCII digits, mirroring domain::normalize. Only digit
/// characters are mapped; every other character keeps its strict meaning,
/// so "۱٫۵" or "1 2" still fail to parse as a whole number.
fn digits_to_ascii(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '۰'..='۹' => char::from(b'0' + (c as u32 - '۰' as u32) as u8),
            '٠'..='٩' => char::from(b'0' + (c as u32 - '٠' as u32) as u8),
            _ => c,
        })
        .collect()
}

fn parse_u32_input(text: &str) -> Option<u32> {
    digits_to_ascii(text).parse().ok()
}

/// Pick the message language. Error-code prefixes ("2: ", "4: ", ...) are
/// part of both texts so codes, exit statuses and the JSON envelope are
/// identical in either language.
fn tr<'a>(fa: bool, en: &'a str, fa_text: &'a str) -> &'a str {
    if fa { fa_text } else { en }
}

/// Localize a message from an internal layer (domain, application,
/// storage, Windows provider) at the CLI boundary. Known messages and
/// known templates are translated with their code prefix and any
/// interpolated id/value preserved; unknown provider or OS text is
/// returned unchanged rather than given a fabricated translation.
fn localize_message(message: &str) -> String {
    const KNOWN: &[(&str, &str)] = &[
        (
            "2: A profile with this name already exists.",
            "2: پروفایلی با این نام از قبل وجود دارد.",
        ),
        ("2: Bad value.", "2: مقدار نامعتبر است."),
        (
            "2: Duplicate setting and target.",
            "2: تنظیم و مقصد تکراری است.",
        ),
        (
            "2: Enter a valid profile name.",
            "2: نام معتبری برای پروفایل وارد کنید.",
        ),
        ("2: Expected mute state", "2: وضعیت بی‌صدا مورد انتظار بود."),
        ("2: Expected volume", "2: مقدار صدا مورد انتظار بود."),
        (
            "2: History entry does not exist.",
            "2: این ورودی در تاریخچه وجود ندارد.",
        ),
        ("2: History is disabled.", "2: تاریخچه غیرفعال است."),
        ("2: Invalid change label.", "2: برچسب تغییر نامعتبر است."),
        (
            "2: Invalid local data key.",
            "2: کلید دادهٔ محلی نامعتبر است.",
        ),
        ("2: Invalid setting target.", "2: مقصد تنظیم نامعتبر است."),
        (
            "2: Local data value is too large.",
            "2: مقدار دادهٔ محلی بیش از حد بزرگ است.",
        ),
        ("2: Nothing to apply.", "2: چیزی برای اعمال وجود ندارد."),
        ("2: Profile does not exist.", "2: این پروفایل وجود ندارد."),
        (
            "2: Profile exceeds 256 KiB.",
            "2: حجم پروفایل از 256 کیلوبایت بیشتر است.",
        ),
        (
            "2: Profile has too many settings.",
            "2: تعداد تنظیم‌های پروفایل بیش از حد زیاد است.",
        ),
        ("2: Rule changed.", "2: قاعده تغییر کرده است."),
        (
            "2: Select 0, 10, 30, or 100 runs.",
            "2: یکی از مقادیر 0، 10، 30 یا 100 اجرا را انتخاب کنید.",
        ),
        (
            "2: Setting data too large.",
            "2: دادهٔ تنظیم بیش از حد بزرگ است.",
        ),
        ("2: Stale.", "2: داده قدیمی است."),
        (
            "2: Too many changes in one review.",
            "2: تعداد تغییرها در یک بررسی بیش از حد زیاد است.",
        ),
        (
            "2: Too many profiles.",
            "2: تعداد پروفایل‌ها بیش از حد زیاد است.",
        ),
        (
            "2: Unknown Windows settings page",
            "2: صفحهٔ تنظیمات ویندوز شناخته‌شده نیست.",
        ),
        (
            "2: Unknown information source",
            "2: منبع اطلاعات شناخته‌شده نیست.",
        ),
        ("2: Unknown setting.", "2: تنظیم ناشناخته است."),
        (
            "2: Unsupported profile version.",
            "2: نسخهٔ پروفایل پشتیبانی نمی‌شود.",
        ),
        (
            "3: Adapter identity changed",
            "3: هویت آداپتور تغییر کرده است.",
        ),
        ("3: Battery status unknown", "3: وضعیت باتری مشخص نیست."),
        ("3: Build unavailable", "3: اطلاعات نسخه در دسترس نیست."),
        (
            "3: Cannot create the app data folder.",
            "3: پوشهٔ دادهٔ برنامه ساخته نشد.",
        ),
        (
            "3: Cannot create the writer lock.",
            "3: قفل نویسنده ساخته نشد.",
        ),
        (
            "3: Cannot open the profile file.",
            "3: فایل پروفایل باز نشد.",
        ),
        (
            "3: Cannot read the profile file.",
            "3: فایل پروفایل خوانده نشد.",
        ),
        (
            "3: Cannot save in this location.",
            "3: ذخیره در این مکان ممکن نیست.",
        ),
        (
            "3: Cannot save the local journal. Check disk space and permissions.",
            "3: دفتر ثبت محلی ذخیره نشد. فضای دیسک و دسترسی‌ها را بررسی کنید.",
        ),
        (
            "3: Could not finish writing this profile.",
            "3: نوشتن این پروفایل کامل نشد.",
        ),
        (
            "3: Could not save the profile file.",
            "3: فایل پروفایل ذخیره نشد.",
        ),
        (
            "3: Could not serialize local data.",
            "3: دادهٔ محلی سریال‌سازی نشد.",
        ),
        (
            "3: Could not serialize profile.",
            "3: پروفایل سریال‌سازی نشد.",
        ),
        ("3: Could not verify write", "3: نوشتن تأیید نشد."),
        (
            "3: Damaged database. Restore a backup before applying changes.",
            "3: پایگاه داده آسیب دیده است. پیش از اعمال تغییرها یک نسخهٔ پشتیبان را بازگردانید.",
        ),
        (
            "3: Display configuration is changing. Refresh again.",
            "3: پیکربندی نمایشگر در حال تغییر است. دوباره تازه‌سازی کنید.",
        ),
        (
            "3: Empty local database statement.",
            "3: دستور پایگاه دادهٔ محلی خالی است.",
        ),
        (
            "3: Inconsistent audio reading.",
            "3: خواندن صدا ناسازگار است.",
        ),
        (
            "3: Inconsistent setting reading.",
            "3: خواندن تنظیم ناسازگار است.",
        ),
        (
            "3: Invalid database path.",
            "3: مسیر پایگاه داده نامعتبر است.",
        ),
        ("3: Invalid history epoch.", "3: زمان تاریخچه نامعتبر است."),
        (
            "3: Invalid local data. Back up the data folder before restoring it.",
            "3: دادهٔ محلی نامعتبر است. پیش از بازگردانی، از پوشهٔ داده نسخهٔ پشتیبان بگیرید.",
        ),
        (
            "3: Invalid local database text.",
            "3: متن پایگاه دادهٔ محلی نامعتبر است.",
        ),
        (
            "3: Invalid retention policy.",
            "3: سیاست نگهداری تاریخچه نامعتبر است.",
        ),
        (
            "3: Invalid volume scalar returned by device",
            "3: دستگاه مقدار نامعتبر برای صدا برگرداند.",
        ),
        (
            "3: Local application data is unavailable.",
            "3: دادهٔ محلی برنامه در دسترس نیست.",
        ),
        (
            "3: Managed by your organization.",
            "3: این مورد توسط سازمان شما مدیریت می‌شود.",
        ),
        ("3: Missing endpoint text", "3: متن نقطهٔ پایانی وجود ندارد."),
        (
            "3: Missing local database field.",
            "3: فیلد پایگاه دادهٔ محلی وجود ندارد.",
        ),
        (
            "3: Missing raw audio reading.",
            "3: خواندن خام صدا وجود ندارد.",
        ),
        (
            "3: Missing retention policy.",
            "3: سیاست نگهداری تاریخچه وجود ندارد.",
        ),
        ("3: No active displays", "3: نمایشگر فعالی وجود ندارد."),
        (
            "3: Output disconnected. Reconnect it or select another output.",
            "3: خروجی قطع شده است. آن را دوباره وصل کنید یا خروجی دیگری انتخاب کنید.",
        ),
        ("3: Output disconnected.", "3: خروجی قطع شده است."),
        ("3: Power source unknown", "3: منبع تغذیه مشخص نیست."),
        ("3: SQL too long.", "3: دستور SQL بیش از حد طولانی است."),
        (
            "3: Select a connected audio output",
            "3: یک خروجی صدای متصل انتخاب کنید.",
        ),
        ("3: System time unavailable", "3: زمان سیستم در دسترس نیست."),
        (
            "3: Unable to read the saved rules. Back up the data folder before restoring it.",
            "3: قواعد ذخیره‌شده خوانده نشد. پیش از بازگردانی، از پوشهٔ داده نسخهٔ پشتیبان بگیرید.",
        ),
        ("3: Unknown error.", "3: خطای ناشناخته."),
        (
            "3: Unrecognized database. Back up the data folder before restoring it.",
            "3: پایگاه داده شناخته نشد. پیش از بازگردانی، از پوشهٔ داده نسخهٔ پشتیبان بگیرید.",
        ),
        (
            "3: Unsupported database version. Open it with a compatible app version.",
            "3: نسخهٔ پایگاه داده پشتیبانی نمی‌شود. آن را با نسخهٔ سازگار برنامه باز کنید.",
        ),
        (
            "3: Windows directory unavailable",
            "3: پوشهٔ ویندوز در دسترس نیست.",
        ),
        (
            "4: Another copy is still initializing. Try again in a moment.",
            "4: نسخهٔ دیگری هنوز در حال راه‌اندازی است. کمی بعد دوباره تلاش کنید.",
        ),
        (
            "4: Another operation is in progress. Try again when it finishes.",
            "4: عملیات دیگری در جریان است. پس از پایان آن دوباره تلاش کنید.",
        ),
        (
            "4: Cannot verify volume before unmuting.",
            "4: پیش از لغو بی‌صدا، مقدار صدا تأیید نشد.",
        ),
        ("4: Changed.", "4: مقدار تغییر کرده است."),
        (
            "4: Confirm replacement of the existing file.",
            "4: جایگزینی فایل موجود را تأیید کنید.",
        ),
        (
            "4: Confirm the volume increase or unmute separately.",
            "4: افزایش صدا یا لغو بی‌صدا را جداگانه تأیید کنید.",
        ),
        (
            "4: Local database is busy. Close other writers and try again.",
            "4: پایگاه دادهٔ محلی مشغول است. نویسنده‌های دیگر را ببندید و دوباره تلاش کنید.",
        ),
        (
            "4: Recover the interrupted operation first.",
            "4: ابتدا عملیات قطع‌شده را بازیابی کنید.",
        ),
        (
            "4: Review interrupted changes before changing history retention.",
            "4: پیش از تغییر نگهداری تاریخچه، تغییرهای قطع‌شده را بررسی کنید.",
        ),
        (
            "4: Review interrupted changes before clearing history.",
            "4: پیش از پاک‌کردن تاریخچه، تغییرهای قطع‌شده را بررسی کنید.",
        ),
        (
            "4: Review interrupted changes first.",
            "4: ابتدا تغییرهای قطع‌شده را بررسی کنید.",
        ),
        (
            "4: Rollback eligibility changed. Review again.",
            "4: شرایط بازگردانی تغییر کرده است. دوباره بررسی کنید.",
        ),
        (
            "4: Select and confirm a local audio output.",
            "4: یک خروجی صدای محلی انتخاب و تأیید کنید.",
        ),
        (
            "4: The observed target changed. Refresh and review again.",
            "4: مقصد مشاهده‌شده تغییر کرده است. تازه‌سازی و دوباره بررسی کنید.",
        ),
        (
            "4: This entry already describes a rollback.",
            "4: این ورودی از قبل یک بازگردانی را شرح می‌دهد.",
        ),
        ("5: Could not verify write", "5: نوشتن تأیید نشد."),
        // Skipped-item reasons from the application layer (no code prefix).
        ("No confirmed change.", "تغییر تأییدشده‌ای وجود ندارد."),
        ("Already restored.", "از قبل بازگردانده شده است."),
        (
            "Resolve the newer change first.",
            "ابتدا تغییر جدیدتر را حل کنید.",
        ),
        ("Already at original value.", "از قبل روی مقدار اصلی است."),
    ];
    if let Some((_, fa_text)) = KNOWN.iter().find(|(en, _)| *en == message) {
        return (*fa_text).to_owned();
    }
    // Known templates: translate the prose, keep ids/values/codes verbatim.
    if let Some(id) = message
        .strip_prefix("2: Invalid value for ")
        .and_then(|rest| rest.strip_suffix('.'))
    {
        return format!("2: مقدار نامعتبر برای {id} است.");
    }
    if let Some(id) = message.strip_prefix("2: Expected boolean for ") {
        return format!("2: برای {id} مقدار بولی مورد انتظار بود.");
    }
    if let Some(id) = message.strip_prefix("2: Expected unsigned DWORD for ") {
        return format!("2: برای {id} مقدار DWORD بدون علامت مورد انتظار بود.");
    }
    if let Some(id) = message.strip_prefix("3: Unknown SPI action for ") {
        return format!("3: اقدام SPI ناشناخته برای {id} است.");
    }
    if let Some(rest) = message.strip_prefix("2: Invalid history entry: ") {
        let detail = match rest {
            "missing id" => "شناسه وجود ندارد",
            "label too long" => "برچسب بیش از حد طولانی است",
            "too many items" => "تعداد موارد بیش از حد زیاد است",
            "unknown status" => "وضعیت ناشناخته است",
            "unknown item status" => "وضعیت مورد ناشناخته است",
            "bad reading" => "خواندن نامعتبر است",
            "bad target" => "مقصد نامعتبر است",
            "bad requested value" => "مقدار درخواستی نامعتبر است",
            "bad verified reading" => "خواندن تأییدشده نامعتبر است",
            other => other,
        };
        return format!("2: ورودی تاریخچه نامعتبر است: {detail}");
    }
    if let Some(rest) = message.strip_prefix("4: ")
        && let Some((id, tail)) = rest.split_once(" changed to ")
        && let Some(value) = tail.strip_suffix(". Refresh and review again.")
    {
        return format!("4: مقدار {id} به {value} تغییر کرد. تازه‌سازی و دوباره بررسی کنید.");
    }
    if let Some(value) = message
        .strip_prefix("Changed later. Kept ")
        .and_then(|rest| rest.strip_suffix('.'))
    {
        return format!("بعداً تغییر کرده است. مقدار {value} نگه داشته شد.");
    }
    if let Some(rest) = message.strip_prefix("5: Recording failed after earlier changes. ") {
        return format!(
            "5: ثبت پس از تغییرهای قبلی ناموفق بود. {}",
            localize_message(rest)
        );
    }
    if let Some(rest) =
        message.strip_prefix("5: Cannot commit the final outcome. Review interrupted operations. ")
    {
        return format!(
            "5: نتیجهٔ نهایی ثبت نشد. عملیات قطع‌شده را بررسی کنید. {}",
            localize_message(rest)
        );
    }
    if let Some(rest) = message.strip_prefix("3: SQLite error ")
        && let Some((code, _)) = rest.split_once(". Close the app")
    {
        return format!(
            "3: خطای SQLite {code}. برنامه را ببندید، از پوشهٔ داده نسخهٔ پشتیبان بگیرید و نسخهٔ سالم شناخته‌شده را بازگردانید."
        );
    }
    if let Some(rest) = message.strip_prefix("3: Windows Settings could not open (")
        && let Some(code) = rest.strip_suffix(')')
    {
        return format!("3: تنظیمات ویندوز باز نشد ({code}).");
    }
    // Skipped rows are "setting.id: <reason>": localize the reason only.
    if let Some((head, rest)) = message.split_once(": ")
        && !head.contains(char::is_whitespace)
    {
        let localized = localize_message(rest);
        if localized != rest {
            return format!("{head}: {localized}");
        }
    }
    message.to_owned()
}

/// Apply --fa to an error crossing the CLI boundary, preserving its typed
/// exit code and any result data attached to it.
fn localize_error(fa: bool, mut error: CliError) -> CliError {
    if fa {
        error.message = localize_message(&error.message);
    }
    error
}

type Result<T> = std::result::Result<T, CliError>;

/// The one --json contract: every success and every error is a single
/// envelope {"ok":bool,"code":int,"data":...,"error":null|string} on
/// stdout, where `code` is the process exit code.
fn envelope(code: i32, data: Value, error: Option<String>) -> Value {
    json!({"ok": code == 0, "code": code, "data": data, "error": error})
}

fn warn_corrupt(engine: &Engine, fa: bool) {
    if let Ok((profiles, runs)) = engine.corrupt_rows()
        && profiles + runs > 0
    {
        if fa {
            eprintln!(
                "هشدار: {profiles} پروفایل آسیب‌دیده و {runs} ورودی تاریخچهٔ آسیب‌دیده نادیده گرفته شد، نه حذف."
            );
        } else {
            eprintln!(
                "Warning: {profiles} damaged profile(s) and {runs} damaged history entr(ies) were skipped, not deleted."
            );
        }
    }
}

/// Input kind for a directly editable setting, or None when the domain
/// does not support the id. Only supported kinds are advertised; an
/// unknown direct entry is skipped instead of being offered as a boolean
/// switch it would never validate as.
fn input_for(id: &str) -> Option<Value> {
    if id == "mouse.lines" {
        // Same 0..=100 cap domain::validate enforces; advertising a wider
        // range would offer values set then rejects.
        Some(json!({"type":"integer_or_page","min":0,"max":100}))
    } else if let Some((min, max)) = domain::numeric_bounds(id) {
        Some(json!({"type":"integer","min":min,"max":max}))
    } else if domain::is_boolean(id) {
        Some(json!({"type":"boolean"}))
    } else {
        None
    }
}

fn control_catalog(fa: bool) -> Vec<Value> {
    catalog::entries()
        .iter()
        .filter(|e| e.kind == "direct")
        .filter_map(|e| {
            let input = input_for(e.id)?;
            Some(
                json!({"id":e.id,"title":e.title(fa),"category":e.category,"input":input,
                "target":if e.id.starts_with("audio."){"output"}else{"user"}}),
            )
        })
        .collect()
}

fn setting_value(id: &str, text: &str, fa: bool) -> Result<Value> {
    let value = match (id, text) {
        ("mouse.lines", "page") => json!({"mode":"page"}),
        ("mouse.lines", num) => {
            json!({"mode":"lines","count":parse_u32_input(num).ok_or_else(||CliError::from(tr(fa, "2: Enter a nonnegative line count or page.", "2: تعداد خط نامنفی یا page وارد کنید.")))?})
        }
        (_, "true" | "on") => json!(true),
        (_, "false" | "off") => json!(false),
        (_, num) => json!(parse_u32_input(num).ok_or_else(|| {
            CliError::from(tr(
                fa,
                "2: Enter a whole number or true/false.",
                "2: یک عدد صحیح یا true/false وارد کنید.",
            ))
        })?),
    };
    domain::validate(id, &value)?;
    Ok(value)
}

fn list_outputs(outputs: &[Output]) -> Value {
    Value::Array(
        outputs
            .iter()
            .map(|o| json!({"id":o.id,"name":o.name,"default":o.default}))
            .collect(),
    )
}
fn target(id: &str, requested: Option<&str>, outputs: &[Output], fa: bool) -> Result<String> {
    if !id.starts_with("audio.") {
        if requested.is_some() {
            return Err(tr(
                fa,
                "2: --output only applies to audio.",
                "2: گزینهٔ --output فقط برای صدا کاربرد دارد.",
            )
            .into());
        }
        return Ok("user".into());
    }
    // Endpoint ids are opaque, but a user retyping one with Persian or
    // Arabic-Indic digits means the same id.
    let requested = requested.map(digits_to_ascii);
    outputs
        .iter()
        .find(|o| requested.as_deref().map_or(o.default, |s| s == o.id))
        .map(|o| o.id.clone())
        .ok_or_else(|| {
            CliError::from(tr(
                fa,
                "3: Output unavailable. Use outputs to list connected endpoints.",
                "3: خروجی در دسترس نیست. برای فهرست نقاط پایانی متصل از outputs استفاده کنید.",
            ))
        })
}

fn resolve(
    settings: &mut [Setting],
    outputs: &[Output],
    mappings: &[String],
    fa: bool,
) -> Result<bool> {
    let mut ids = std::collections::BTreeMap::new();
    for spec in mappings {
        let Some((reference, id)) = spec.split_once('=') else {
            return Err(tr(
                fa,
                "2: Supply a mapping such as output:1=DEVICE_ID.",
                "2: نگاشتی مانند output:1=DEVICE_ID ارائه کنید.",
            )
            .into());
        };
        // "output:۱" is the same reference as "output:1"; canonicalizing
        // first also makes output:1 and output:۱ duplicates of each other.
        let reference = digits_to_ascii(reference);
        if !domain::is_portable(&reference)
            || !settings.iter().any(|s| s.target == reference)
            || ids.insert(reference, digits_to_ascii(id)).is_some()
        {
            return Err(tr(
                fa,
                "2: Duplicate or unknown output reference.",
                "2: ارجاع خروجی تکراری یا ناشناخته است.",
            )
            .into());
        }
    }
    let mut mapped = false;
    let mut used = std::collections::BTreeMap::new();
    for s in settings.iter_mut().filter(|s| s.id.starts_with("audio.")) {
        let reference = s.target.as_str();
        let wanted = if domain::is_portable(reference) {
            // Only an explicit --map counts as mapped (and needs output
            // confirmation). A bare output:1 resolves to the current
            // default output, which the review already shows.
            if ids.contains_key(reference) {
                mapped = true;
            }
            if reference != "output:1" && !ids.contains_key(reference) {
                return Err(if fa {
                    format!("4: پیش از اعمال، {reference} را با --map نگاشت کنید.")
                } else {
                    format!("4: Map {reference} with --map before applying.")
                }
                .into());
            }
            ids.get(reference).map(String::as_str)
        } else {
            Some(reference)
        };
        let output = target(&s.id, wanted, outputs, fa)?;
        if let Some(other) = used.insert(output.clone(), reference.to_owned())
            && other != reference
        {
            return Err(tr(
                fa,
                "4: Each profile output must map to a distinct device.",
                "4: هر خروجی پروفایل باید به دستگاهی متفاوت نگاشت شود.",
            )
            .into());
        }
        s.target = output;
    }
    Ok(mapped)
}

fn drafts(
    provider: &mut dyn SettingsProvider,
    settings: Vec<Setting>,
    fa: bool,
) -> Result<Vec<DraftChange>> {
    if settings.is_empty() {
        return Err(tr(
            fa,
            "2: Empty profiles cannot be applied.",
            "2: پروفایل خالی قابل اعمال نیست.",
        )
        .into());
    }
    let mut changes = Vec::new();
    for Setting { id, target, value } in settings {
        domain::validate(&id, &value)?;
        let before = provider.read(&id, &target).map_err(provider_error)?;
        before.check(&id, &target)?;
        let change = DraftChange { before, value };
        if !change.is_noop() {
            changes.push(change)
        }
    }
    changes.sort_by(|a, b| domain::order(a).cmp(&domain::order(b)));
    Ok(changes)
}

struct Review<'a> {
    changes: Vec<DraftChange>,
    skipped: Vec<String>,
    profile: Option<&'a str>,
    undo: Option<&'a str>,
    mapping: bool,
}
impl Review<'_> {
    fn new(changes: Vec<DraftChange>) -> Self {
        Self {
            changes,
            skipped: Vec::new(),
            profile: None,
            undo: None,
            mapping: false,
        }
    }
    fn preview(&self, retention: usize, outputs: &[Output]) -> Value {
        let rows:Vec<_>=self.changes.iter().map(|c|{
            let device=outputs.iter().find(|o|o.id==c.before.target).map(|o|&o.name);
            json!({"id":c.before.id,"target":c.before.target,"device":device,"current":c.before.value,
                "requested":domain::display_value(&c.before.id,&c.value),
                "audioWarning":domain::needs_confirmation(c)})
        }).collect();
        json!({"profile":self.profile,"undoOf":self.undo,"changes":rows,
            "skipped":self.skipped,"historyLimit":retention,"confirmOutput":self.mapping,
            "requiresConfirmation":self.mapping||retention==0||self.changes.iter().any(domain::needs_confirmation)})
    }
}
fn confirm(prompt: &str, preview: &Value, fa: bool) -> Result<()> {
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        return Err(if fa {
            format!("4: تأیید در کنسول تعاملی لازم است. {prompt}")
        } else {
            format!("4: Confirmation required in an interactive console. {prompt}")
        }
        .into());
    }
    let mut stderr = io::stderr().lock();
    writeln!(
        stderr,
        "{preview:#}\n{prompt}\n{}",
        tr(
            fa,
            "Type YES to continue or press Enter to cancel.",
            "برای ادامه YES بنویسید یا برای لغو Enter بزنید."
        )
    )
    .map_err(|e| CliError::from(e.to_string()))?;
    stderr.flush().map_err(|e| CliError::from(e.to_string()))?;
    let mut answer = String::new();
    io::stdin()
        .read_line(&mut answer)
        .map_err(|e| CliError::from(e.to_string()))?;
    if answer.trim() == "YES" {
        Ok(())
    } else {
        Err(tr(
            fa,
            "4: Cancelled. No changes written.",
            "4: لغو شد. هیچ تغییری نوشته نشد.",
        )
        .into())
    }
}

/// Write one result: the JSON envelope under --json, otherwise the same
/// data pretty-printed for a human, as before.
fn write_output<W: Write>(
    stream: &mut W,
    as_json: bool,
    code: i32,
    data: &Value,
    error: Option<&str>,
) -> io::Result<()> {
    if as_json {
        writeln!(
            stream,
            "{}",
            envelope(code, data.clone(), error.map(str::to_owned))
        )
    } else {
        writeln!(stream, "{data:#}")
    }
}

fn show(as_json: bool, data: Value) -> Result<()> {
    show_with_code(as_json, 0, data, None)
}

fn show_with_code(as_json: bool, code: i32, data: Value, error: Option<String>) -> Result<()> {
    let mut stream = io::stdout().lock();
    write_output(&mut stream, as_json, code, &data, error.as_deref())
        .map_err(|e| CliError::from(e.to_string()))
}

/// Show a result whose side effect already happened (a recorded apply, an
/// accepted Windows Settings launch). If stdout fails now, the caller must
/// not mistake it for "nothing happened" and retry: exit code 6, a message
/// stating the side effect succeeded but output failed, and the result
/// data attached for the JSON envelope.
fn show_after_side_effect(
    as_json: bool,
    code: i32,
    data: Value,
    error: Option<String>,
    done: &str,
    fa: bool,
) -> Result<()> {
    let mut stream = io::stdout().lock();
    show_after_side_effect_to(&mut stream, as_json, code, data, error, done, fa)
}

fn show_after_side_effect_to<W: Write>(
    stream: &mut W,
    as_json: bool,
    code: i32,
    data: Value,
    error: Option<String>,
    done: &str,
    fa: bool,
) -> Result<()> {
    let written = write_output(stream, as_json, code, &data, error.as_deref());
    written.map_err(|e| {
        CliError::with_data(
            6,
            if fa {
                format!(
                    "6: {done}، اما نوشتن نتیجه در stdout ناموفق بود: {e}. \
                     اثر جانبی از قبل رخ داده است؛ بدون بررسی دوباره تلاش نکنید."
                )
            } else {
                format!(
                    "6: {done}, but writing the result to stdout failed: {e}. \
                     The side effect already happened; do not retry blindly."
                )
            },
            data,
        )
    })
}

fn execute(
    engine: &mut Engine,
    p: &mut WindowsProvider,
    mut review: Review<'_>,
    mode: Mode,
    as_json: bool,
    fa: bool,
) -> Result<i32> {
    if fa {
        review.skipped = review
            .skipped
            .iter()
            .map(|row| localize_message(row))
            .collect();
    }
    let outputs = if review
        .changes
        .iter()
        .any(|c| c.before.id.starts_with("audio."))
    {
        p.outputs().map_err(provider_error)?
    } else {
        Vec::new()
    };
    let retention = engine.retention()?;
    let preview = review.preview(retention, &outputs);
    if !mode.apply || review.changes.is_empty() {
        let code = skipped_exit_code(&review.skipped);
        let error = (code != 0).then(|| {
            if fa {
                format!(
                    "4: {} مورد درخواستی نادیده گرفته شد؛ فهرست موارد نادیده‌گرفته‌شده را ببینید.",
                    review.skipped.len()
                )
            } else {
                format!(
                    "4: {} requested item(s) were skipped; see the skipped list.",
                    review.skipped.len()
                )
            }
        });
        let data = review_data(
            !mode.apply,
            false,
            preview,
            None,
            &review.skipped,
            review.changes.len(),
        );
        show_with_code(as_json, code, data, error)?;
        return Ok(code);
    }
    let mut warnings = Vec::new();
    if review.mapping {
        warnings.push(tr(
            fa,
            "Confirm the mapped output devices shown above.",
            "دستگاه‌های خروجی نگاشت‌شدهٔ بالا را تأیید کنید.",
        ))
    }
    if retention == 0 {
        warnings.push(tr(
            fa,
            "History is off. This command cannot be undone after exit.",
            "تاریخچه خاموش است. این فرمان پس از خروج قابل بازگردانی نیست.",
        ))
    }
    if review.changes.iter().any(domain::needs_confirmation) {
        warnings.push(tr(
            fa,
            "Volume will increase or an output will be unmuted.",
            "صدا افزایش می‌یابد یا خروجی از بی‌صدا خارج می‌شود.",
        ))
    }
    if !warnings.is_empty() {
        confirm(&warnings.join("\n"), &preview, fa)?
    }
    let run = engine.apply(
        p,
        &review.changes,
        "cli",
        review.profile,
        review.undo,
        !warnings.is_empty(),
    )?;
    let outcome = AppliedOutcome::of(&run);
    let code = outcome.exit_code(&review.skipped);
    let error = outcome.error_message(&review.skipped, fa);
    let data = review_data(
        false,
        true,
        preview,
        Some(json!(run)),
        &review.skipped,
        review.changes.len(),
    );
    show_after_side_effect(
        as_json,
        code,
        data,
        error,
        tr(
            fa,
            "The apply completed and its run was recorded",
            "اعمال کامل شد و اجرای آن ثبت شد",
        ),
        fa,
    )?;
    Ok(code)
}

/// One data shape for a review, whether it was a dry run or applied:
/// {dryRun, applied, review, run, skipped, counts:{changes, skipped}}.
/// `run` is null until an apply records one; `review` is present in both.
fn review_data(
    dry_run: bool,
    applied: bool,
    review: Value,
    run: Option<Value>,
    skipped: &[String],
    changes: usize,
) -> Value {
    json!({"dryRun": dry_run, "applied": applied, "review": review,
        "run": run, "skipped": skipped,
        "counts": {"changes": changes, "skipped": skipped.len()}})
}

/// Typed outcome of an applied run, read from the run's verified item
/// states only. The exit code is derived from this enum plus the skipped
/// list, never by parsing provider error text: a failed run whose item
/// error happens to say "5: partial" still exits 3 (unavailable), not 5.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AppliedOutcome {
    Verified,
    Partial,
    Uncertain,
    Failed,
}

impl AppliedOutcome {
    fn of(run: &Run) -> Self {
        match run.status.as_str() {
            "verified" => Self::Verified,
            "partial" => Self::Partial,
            "uncertain" => Self::Uncertain,
            _ => Self::Failed,
        }
    }

    /// Exit codes: verified with nothing skipped is 0. Skipped items mean
    /// the requested work only partly happened, so a verified run with
    /// skips exits 5, like a partial or uncertain run. A failed run (no
    /// change verified) exits 3.
    fn exit_code(self, skipped: &[String]) -> i32 {
        match self {
            Self::Verified if skipped.is_empty() => 0,
            Self::Verified | Self::Partial | Self::Uncertain => 5,
            Self::Failed => 3,
        }
    }

    fn error_message(self, skipped: &[String], fa: bool) -> Option<String> {
        match self {
            Self::Verified if skipped.is_empty() => None,
            Self::Verified => Some(if fa {
                format!(
                    "5: اعمال شد، اما {} مورد درخواستی نادیده گرفته شد.",
                    skipped.len()
                )
            } else {
                format!(
                    "5: Applied, but {} requested item(s) were skipped.",
                    skipped.len()
                )
            }),
            Self::Partial => Some(
                tr(
                    fa,
                    "5: Only part of the requested changes were verified.",
                    "5: فقط بخشی از تغییرهای درخواستی تأیید شد.",
                )
                .into(),
            ),
            Self::Uncertain => Some(
                tr(
                    fa,
                    "5: The result of a change could not be verified.",
                    "5: نتیجهٔ یک تغییر تأیید نشد.",
                )
                .into(),
            ),
            Self::Failed => Some(
                tr(
                    fa,
                    "3: No change was verified; the apply failed.",
                    "3: هیچ تغییری تأیید نشد؛ اعمال ناموفق بود.",
                )
                .into(),
            ),
        }
    }
}

/// A review that skipped items (for example a partial undo) is a conflict
/// to resolve, code 4, whether or not other changes were reviewable.
fn skipped_exit_code(skipped: &[String]) -> i32 {
    if skipped.is_empty() { 0 } else { 4 }
}

const TEMPLATES: [(&str, &str); 3] = [
    ("Presentation", "ارائه"),
    ("Silent study", "مطالعه بی‌صدا"),
    ("Daily work", "کار روزانه"),
];

/// Settings in each built-in template, in TEMPLATES order. "Daily work"
/// snapshots every directly editable catalog entry, so its count is the
/// number of direct entries. Keep in sync with template() below.
fn template_count(index: usize) -> usize {
    match index {
        0 => 3,
        1 => 2,
        _ => catalog::entries()
            .iter()
            .filter(|e| e.kind == "direct")
            .count(),
    }
}

/// Saved profiles plus the built-in templates not shadowed by a saved
/// name, each with its setting count.
fn profile_list(profiles: &[Profile], fa: bool) -> Value {
    let mut names: Vec<_> = profiles
        .iter()
        .map(|p| json!({"name":p.name,"count":p.settings.len(),"template":false}))
        .collect();
    for (index, (en, fa_name)) in TEMPLATES.iter().enumerate() {
        let name = if fa { fa_name } else { en };
        if !profiles
            .iter()
            .any(|p| domain::normalize(&p.name) == domain::normalize(name))
        {
            names.push(json!({"name":name,"count":template_count(index),"template":true}));
        }
    }
    Value::Array(names)
}

/// Snapshot every directly editable setting for the "Daily work" template.
/// Settings that cannot be read are reported in the skipped list, in the
/// same "id: reason" shape as undo, instead of being silently dropped, so
/// the resulting profile is never silently incomplete.
fn daily_work(
    provider: &mut dyn SettingsProvider,
    devices: std::result::Result<Vec<Output>, String>,
    fa: bool,
) -> (Vec<Setting>, Vec<String>) {
    let mut rows = Vec::new();
    let mut skipped = Vec::new();
    for e in catalog::entries().iter().filter(|e| e.kind == "direct") {
        let resolved = match &devices {
            Err(err) if e.id.starts_with("audio.") => Err(err.clone()),
            Ok(devices) => target(e.id, None, devices, fa).map_err(|e| e.message),
            Err(_) => target(e.id, None, &[], fa).map_err(|e| e.message),
        };
        match resolved.and_then(|t| provider.read(e.id, &t).map(|v| (t, v))) {
            Ok((target, value)) => rows.push(Setting {
                id: e.id.into(),
                target,
                value: value.value,
            }),
            Err(err) => skipped.push(format!("{}: {err}", e.id)),
        }
    }
    (rows, skipped)
}

/// Returns the profile plus any settings skipped while building it.
fn template(name: &str, p: &mut WindowsProvider, fa: bool) -> Result<(Profile, Vec<String>)> {
    let key = domain::normalize(name);
    let Some(index) = TEMPLATES
        .iter()
        .position(|(en, fa)| domain::normalize(en) == key || domain::normalize(fa) == key)
    else {
        return Err(tr(fa, "2: Unknown profile.", "2: پروفایل ناشناخته است.").into());
    };
    let entry = |id: &str, value: Value| Setting {
        id: id.into(),
        target: if id.starts_with("audio.") {
            "output:1"
        } else {
            "user"
        }
        .into(),
        value,
    };
    let (settings, skipped) = match index {
        0 => (
            vec![
                entry("audio.volume", json!(32)),
                entry("mouse.speed", json!(7)),
                entry("mouse.lines", json!({"mode":"lines","count":2})),
            ],
            Vec::new(),
        ),
        1 => (
            vec![
                entry("audio.mute", json!(true)),
                entry("mouse.lines", json!({"mode":"lines","count":6})),
            ],
            Vec::new(),
        ),
        _ => {
            let devices = p.outputs();
            daily_work(p, devices, fa)
        }
    };
    Ok((
        Profile {
            name: name.to_owned(),
            settings,
        },
        skipped,
    ))
}

/// Every error leaving dispatch crosses this boundary, so internal-layer
/// messages are localized here even when they propagated with `?`.
fn dispatch(options: Options) -> Result<i32> {
    let fa = options.fa;
    dispatch_inner(options).map_err(|error| localize_error(fa, error))
}

fn dispatch_inner(
    Options {
        cmd,
        json: as_json,
        fa,
    }: Options,
) -> Result<i32> {
    match cmd {
        Command::Controls => show(as_json, Value::Array(control_catalog(fa)))?,
        Command::Search { query } => {
            let hits = catalog::search(&query);
            if as_json {
                let found:Vec<_>=hits.into_iter().map(|h|{
                    let e=h.entry;
                    json!({"title":e.title(fa),"id":e.id,"route":e.route,"path":e.path(fa),"category":e.category,
                           "method":e.kind,"reason":h.reason(fa),"suggestion":h.value,"requirement":e.requirement(fa)})
                }).collect();
                show(true, Value::Array(found))?;
            } else {
                let mut stream = io::stdout().lock();
                if hits.is_empty() {
                    writeln!(
                        stream,
                        "{}",
                        if fa {
                            "موردی پیدا نشد"
                        } else {
                            "No matches."
                        }
                    )
                    .map_err(|e| CliError::from(e.to_string()))?;
                }
                for h in hits {
                    let e = h.entry;
                    writeln!(
                        stream,
                        "{}\t{}\t{}\t{}\t{}\t{}{}",
                        e.id,
                        e.title(fa),
                        e.method(fa),
                        e.path(fa),
                        e.route,
                        e.requirement(fa),
                        h.value.map(|v| format!(" {v}%")).unwrap_or_default()
                    )
                    .map_err(|e| CliError::from(e.to_string()))?;
                }
            }
        }
        Command::Open { route } => {
            let entry = catalog::link_for_route(&route).ok_or_else(|| {
                CliError::from(tr(
                    fa,
                    "2: Unknown Windows page. Use a route returned by search.",
                    "2: صفحهٔ ویندوز ناشناخته است. از مسیری استفاده کنید که جست‌وجو برگردانده است.",
                ))
            })?;
            let suffix = entry.suffix.ok_or_else(|| {
                CliError::from(tr(
                    fa,
                    "2: Page has no Windows link.",
                    "2: این صفحه پیوند ویندوز ندارد.",
                ))
            })?;
            deck_windows::launch(suffix).map_err(provider_error)?;
            // The launch already happened; a stdout failure from here is
            // code 6 with the result attached, not a plain output error.
            show_after_side_effect(
                as_json,
                0,
                json!({"requestAccepted":true,"route":route,"manualPath":entry.path(fa)}),
                None,
                tr(
                    fa,
                    "Windows Settings was asked to open the page",
                    "از تنظیمات ویندوز خواسته شد صفحه را باز کند",
                ),
                fa,
            )?;
        }
        Command::Outputs => show(
            as_json,
            list_outputs(
                &WindowsProvider::new()
                    .map_err(provider_error)?
                    .outputs()
                    .map_err(provider_error)?,
            ),
        )?,
        Command::Get { id, output } => {
            let entry = catalog::find(&id).ok_or_else(|| {
                CliError::from(tr(fa, "2: Unknown setting.", "2: تنظیم ناشناخته است."))
            })?;
            let mut p = WindowsProvider::new().map_err(provider_error)?;
            if entry.kind == "info" && output.is_none() {
                let key = id.trim_start_matches("info.");
                let value = p.info_one(key, fa).map_err(provider_error)?;
                show(as_json, json!({"id":id,"value":value}))?;
            } else if entry.kind == "direct" {
                let devices = if id.starts_with("audio.") {
                    p.outputs().map_err(provider_error)?
                } else {
                    Vec::new()
                };
                let target = target(&id, output.as_deref(), &devices, fa)?;
                let v = p.read(&id, &target).map_err(provider_error)?;
                show(as_json, json!(v))?;
            } else {
                return Err(tr(
                    fa,
                    "2: Select a readable setting.",
                    "2: یک تنظیم قابل خواندن انتخاب کنید.",
                )
                .into());
            }
        }
        Command::History => {
            let engine = Engine::open()?;
            warn_corrupt(&engine, fa);
            show(as_json, json!(engine.history()?))?
        }
        Command::Profile {
            command: ProfileCommand::List,
        } => {
            let engine = Engine::open()?;
            warn_corrupt(&engine, fa);
            let profiles = engine.profiles()?;
            show(as_json, profile_list(&profiles, fa))?;
        }
        Command::Set {
            id,
            value,
            output,
            mode,
        } => {
            let value = setting_value(&id, &value, fa)?;
            let mut p = WindowsProvider::new().map_err(provider_error)?;
            let devices = if id.starts_with("audio.") {
                p.outputs().map_err(provider_error)?
            } else {
                Vec::new()
            };
            let target = target(&id, output.as_deref(), &devices, fa)?;
            let plan = drafts(&mut p, vec![Setting { id, target, value }], fa)?;
            return execute(
                &mut Engine::open()?,
                &mut p,
                Review::new(plan),
                mode,
                as_json,
                fa,
            );
        }
        Command::Profile {
            command:
                ProfileCommand::Apply {
                    name,
                    mappings,
                    mode,
                },
        } => {
            let mut p = WindowsProvider::new().map_err(provider_error)?;
            let mut engine = Engine::open()?;
            let (mut profile, skipped) = match engine
                .profiles()?
                .into_iter()
                .find(|p| domain::normalize(&p.name) == domain::normalize(&name))
            {
                Some(saved) => (saved, Vec::new()),
                None => template(&name, &mut p, fa)?,
            };
            let devices = if profile.settings.iter().any(|s| s.id.starts_with("audio.")) {
                p.outputs().map_err(provider_error)?
            } else {
                Vec::new()
            };
            let mapped = resolve(&mut profile.settings, &devices, &mappings, fa)?;
            // A template that could read nothing still reports its skipped
            // settings through the review instead of a bare empty-profile error.
            let changes = if profile.settings.is_empty() && !skipped.is_empty() {
                Vec::new()
            } else {
                drafts(&mut p, profile.settings, fa)?
            };
            let mut review = Review::new(changes);
            review.skipped = skipped;
            review.profile = Some(&profile.name);
            review.mapping = mapped
                && review
                    .changes
                    .iter()
                    .any(|change| change.before.id.starts_with("audio."));
            return execute(&mut engine, &mut p, review, mode, as_json, fa);
        }
        Command::Undo { run_id, mode } => {
            // Run ids are UUIDs; digits retyped in Persian or
            // Arabic-Indic form still name the same run.
            let run_id = digits_to_ascii(&run_id);
            let mut p = WindowsProvider::new().map_err(provider_error)?;
            let mut engine = Engine::open()?;
            let (changes, skipped) = engine.undo_plan(&mut p, &run_id)?;
            let mut review = Review::new(changes);
            review.undo = Some(&run_id);
            review.skipped = skipped;
            return execute(&mut engine, &mut p, review, mode, as_json, fa);
        }
    }
    Ok(0)
}

/// Whether argv asks for JSON output, detected before parsing so a parse
/// error can still honor the envelope contract. Scanning stops at the
/// "--" separator: a "--json" after it is a positional value, not a flag.
fn argv_requests_json(args: &[String]) -> bool {
    argv_has_flag(args, "--json")
}

/// Whether argv asks for Persian messages, detected before parsing so a
/// parse error can still be introduced in Persian. Clap's own detail
/// (and --help/--version text) stays as clap renders it.
fn argv_requests_fa(args: &[String]) -> bool {
    argv_has_flag(args, "--fa")
}

fn argv_has_flag(args: &[String], flag: &str) -> bool {
    for arg in args.iter().skip(1) {
        if arg == "--" {
            break;
        }
        if arg == flag || arg.starts_with(&format!("{flag}=")) {
            return true;
        }
    }
    false
}

/// Envelope for a clap parse error when --json was requested, or None when
/// clap's own text should be printed instead: no --json in argv, or an
/// explicit --help/--version, which keep the human clap output.
fn parse_error_envelope(args: &[String], error: &clap::Error) -> Option<Value> {
    use clap::error::ErrorKind;
    if !argv_requests_json(args)
        || matches!(
            error.kind(),
            ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
        )
    {
        return None;
    }
    let detail = error.to_string().trim_end().to_owned();
    Some(envelope(
        2,
        Value::Null,
        Some(if argv_requests_fa(args) {
            format!("2: ورودی نامعتبر است.\n{detail}")
        } else {
            detail
        }),
    ))
}

pub fn run() -> i32 {
    let args: Vec<String> = std::env::args().collect();
    let opts = match Options::try_parse_from(&args) {
        Ok(opts) => opts,
        Err(e) => {
            if let Some(envelope) = parse_error_envelope(&args, &e) {
                let mut stream = io::stdout().lock();
                if writeln!(stream, "{envelope}").is_err() {
                    let _ = writeln!(io::stderr(), "{e}");
                }
                return 2;
            }
            let code = e.exit_code();
            if argv_requests_fa(&args)
                && !matches!(
                    e.kind(),
                    clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
                )
            {
                let _ = writeln!(io::stderr(), "2: ورودی نامعتبر است.");
            }
            let _ = e.print();
            return code;
        }
    };
    let as_json = opts.json;
    match dispatch(opts) {
        Ok(code) => code,
        Err(err) => {
            let code = err.code;
            if as_json {
                // One envelope on stdout, carrying any result data the
                // error holds (code 6 after a side effect). If even that
                // write fails, the message still reaches stderr.
                let envelope = envelope(code, err.data, Some(err.message.clone()));
                let mut stream = io::stdout().lock();
                if writeln!(stream, "{envelope}").is_err() {
                    let _ = writeln!(io::stderr(), "{}", err.message);
                }
            } else {
                let _ = writeln!(io::stderr(), "{}", err.message);
            }
            code
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mutating_verbs_are_safe_by_default() {
        for args in [
            vec!["rustdeck", "set", "mouse.speed", "12"],
            vec!["rustdeck", "profile", "apply", "Presentation"],
            vec!["rustdeck", "undo", "id"],
        ] {
            let opts = Options::try_parse_from(&args).unwrap();
            let mode = match opts.cmd {
                Command::Set { mode, .. }
                | Command::Profile {
                    command: ProfileCommand::Apply { mode, .. },
                }
                | Command::Undo { mode, .. } => mode,
                _ => panic!(),
            };
            assert!(!mode.apply);
            assert!(
                Options::try_parse_from(args.iter().copied().chain(["--dry-run", "--apply"]))
                    .is_err()
            );
        }
    }
    #[test]
    fn uninstall_is_not_a_cli_argument() {
        // `--uninstall` is the desktop entry point's standalone host
        // contract only. Routed here (anywhere but as the sole
        // argument) it must be an honest parse error, never a silent
        // success or a swallowed flag on a real command.
        for args in [
            vec!["rustdeck", "--uninstall"],
            vec!["rustdeck", "controls", "--uninstall"],
            vec!["rustdeck", "--uninstall", "controls"],
        ] {
            assert!(Options::try_parse_from(&args).is_err(), "{args:?}");
        }
    }
    #[test]
    fn advertised_controls_use_valid_inputs_in_both_languages() {
        let english = control_catalog(false);
        assert_eq!(
            english.len(),
            catalog::entries()
                .iter()
                .filter(|e| e.kind == "direct")
                .count()
        );
        for (row, translated) in english.iter().zip(control_catalog(true)) {
            let id = row["id"].as_str().unwrap();
            assert_eq!(row["id"], translated["id"]);
            assert_eq!(row["input"], translated["input"]);
            assert!(!translated["title"].as_str().unwrap().trim().is_empty());
            let input = &row["input"];
            if input["type"] == "boolean" {
                for value in ["true", "false"] {
                    assert!(setting_value(id, value, false).is_ok(), "{id}");
                }
            } else {
                for bound in ["min", "max"] {
                    assert!(
                        setting_value(id, &input[bound].to_string(), false).is_ok(),
                        "{id}"
                    );
                }
            }
        }
    }
    #[test]
    fn strict_input() {
        assert_eq!(
            setting_value("mouse.lines", "page", false).unwrap(),
            json!({"mode":"page"})
        );
        assert_eq!(
            setting_value("mouse.lines", "0", false).unwrap(),
            json!({"mode":"lines","count":0})
        );
        for (id, value) in [
            ("audio.volume", "0.1"),
            ("audio.volume", "101"),
            ("keyboard.delay", "4"),
            ("mouse.speed", "0"),
            ("unknown", "1"),
            ("mouse.lines", "4294967295"),
        ] {
            assert!(setting_value(id, value, false).is_err())
        }
        assert_eq!(CliError::from("4: Confirm").code, 4);
        assert_eq!(CliError::from("Failed").code, 1);
        // A provider cannot fake a partial outcome with a "5:" prefix.
        assert_eq!(provider_error("5: partial".into()).code, 3);
        assert_eq!(provider_error("4: Changed.".into()).code, 4);
    }
    #[test]
    fn profile_outputs_never_switch_on_disconnect() {
        let outputs = [
            Output {
                id: "A".into(),
                name: "Same".into(),
                default: false,
            },
            Output {
                id: "B".into(),
                name: "Same".into(),
                default: true,
            },
        ];
        let mut settings = [Setting {
            id: "audio.volume".into(),
            target: "output:1".into(),
            value: json!(32),
        }];
        assert!(resolve(&mut settings, &outputs, &["output:1=A".into()], false).unwrap());
        assert_eq!(settings[0].target, "A");
        // A bare output:1 with no explicit --map resolves to the current
        // default output and does not count as mapped.
        let mut unmapped = [Setting {
            id: "audio.volume".into(),
            target: "output:1".into(),
            value: json!(32),
        }];
        assert!(!resolve(&mut unmapped, &outputs, &[], false).unwrap());
        assert_eq!(unmapped[0].target, "B");
        assert!(resolve(&mut settings, &outputs[1..], &[], false).is_err());
        assert_eq!(target("audio.volume", None, &outputs, false).unwrap(), "B");
        assert!(target("audio.volume", None, &[], false).is_err());
    }
    fn run_with(status: &str, error: Option<&str>) -> Run {
        Run {
            id: "run-1".into(),
            time: 0,
            source: "cli".into(),
            profile: None,
            undo_of: None,
            items: vec![domain::RunItem {
                before: domain::ObservedValue {
                    id: "mouse.speed".into(),
                    target: "user".into(),
                    value: json!(10),
                    raw: json!(10),
                    time: 0,
                },
                requested: json!(7),
                verified: None,
                status: "failed".into(),
                error: error.map(str::to_owned),
            }],
            status: status.into(),
        }
    }
    #[test]
    fn partial_undo_exits_nonzero() {
        let skipped = vec!["mouse.speed: Changed later. Kept 12.".to_owned()];
        // Dry run / review: skipped items are a conflict even when other
        // changes are still reviewable.
        assert_eq!(skipped_exit_code(&[]), 0);
        assert_eq!(skipped_exit_code(&skipped), 4);
        // Apply: a verified run that skipped requested items is partial.
        let outcome = |status: &str| AppliedOutcome::of(&run_with(status, None));
        assert_eq!(outcome("verified").exit_code(&[]), 0);
        assert_eq!(outcome("verified").exit_code(&skipped), 5);
        assert_eq!(outcome("partial").exit_code(&[]), 5);
        assert_eq!(outcome("uncertain").exit_code(&skipped), 5);
        assert_eq!(outcome("failed").exit_code(&skipped), 3);
        // Provider error text is never parsed for the exit code: a failed
        // run whose item error claims "5: partial" exits 3, not 5.
        let fake = run_with("failed", Some("5: partial"));
        assert_eq!(AppliedOutcome::of(&fake).exit_code(&[]), 3);
        assert_eq!(AppliedOutcome::of(&fake).exit_code(&skipped), 3);
    }
    struct FakeProvider {
        unreadable: &'static str,
    }
    impl SettingsProvider for FakeProvider {
        fn read(
            &mut self,
            id: &str,
            target: &str,
        ) -> std::result::Result<domain::ObservedValue, String> {
            if id == self.unreadable {
                return Err("3: Cannot read this setting.".into());
            }
            Ok(domain::ObservedValue {
                id: id.into(),
                target: target.into(),
                value: json!(true),
                raw: json!(true),
                time: 0,
            })
        }
        fn write(
            &mut self,
            _id: &str,
            _target: &str,
            _value: &Value,
        ) -> std::result::Result<(), String> {
            Err("3: Read-only test provider.".into())
        }
    }
    #[test]
    fn daily_work_reports_unread_settings_instead_of_dropping_them() {
        let direct = catalog::entries()
            .iter()
            .filter(|e| e.kind == "direct")
            .count();
        let outputs = vec![Output {
            id: "A".into(),
            name: "Speakers".into(),
            default: true,
        }];
        let (rows, skipped) = daily_work(
            &mut FakeProvider {
                unreadable: "mouse.speed",
            },
            Ok(outputs),
            false,
        );
        assert_eq!(skipped, ["mouse.speed: 3: Cannot read this setting."]);
        assert_eq!(rows.len() + skipped.len(), direct);
        assert!(rows.iter().all(|s| s.id != "mouse.speed"));
        assert!(
            rows.iter()
                .filter(|s| s.id.starts_with("audio."))
                .all(|s| s.target == "A")
        );
        // An outputs failure is reported per audio setting, not swallowed,
        // while non-audio settings are still collected.
        let (rows, skipped) = daily_work(
            &mut FakeProvider { unreadable: "" },
            Err("3: Audio unavailable.".into()),
            false,
        );
        let audio = catalog::entries()
            .iter()
            .filter(|e| e.kind == "direct" && e.id.starts_with("audio."))
            .count();
        assert_eq!(skipped.len(), audio);
        assert!(
            skipped
                .iter()
                .all(|s| s.ends_with(": 3: Audio unavailable."))
        );
        assert_eq!(rows.len() + skipped.len(), direct);
        assert!(rows.iter().all(|s| !s.id.starts_with("audio.")));
    }
    #[test]
    fn reject_unregistered_routes() {
        for route in [
            "ms-settings:display",
            "devices/mouse?x",
            "windowsupdate-action",
            "../devices/mouse",
            "cmd.exe",
            "profile",
        ] {
            let cli = Options::try_parse_from(["rustdeck", "open", route]).unwrap();
            assert_eq!(dispatch(cli).unwrap_err().code, 2)
        }
    }
    #[test]
    fn json_envelope_shape_is_consistent() {
        let success = envelope(0, json!({"a": 1}), None);
        assert_eq!(
            success,
            json!({"ok": true, "code": 0, "data": {"a": 1}, "error": null})
        );
        let failure = envelope(4, Value::Null, Some("4: Conflict.".into()));
        assert_eq!(
            failure,
            json!({"ok": false, "code": 4, "data": null, "error": "4: Conflict."})
        );
        // Exactly these four keys, in success and error alike.
        for value in [&success, &failure] {
            let keys: Vec<_> = value.as_object().unwrap().keys().collect();
            assert_eq!(keys.len(), 4);
            for key in ["ok", "code", "data", "error"] {
                assert!(value.get(key).is_some(), "{key}");
            }
        }
        // write_output emits one envelope line under --json and the bare
        // pretty data otherwise.
        let mut buffer = Vec::new();
        write_output(&mut buffer, true, 0, &json!([1, 2]), None).unwrap();
        let parsed: Value = serde_json::from_slice(&buffer).unwrap();
        assert_eq!(parsed, envelope(0, json!([1, 2]), None));
        let mut buffer = Vec::new();
        write_output(&mut buffer, false, 0, &json!({"a": 1}), None).unwrap();
        assert_eq!(String::from_utf8(buffer).unwrap(), "{\n  \"a\": 1\n}\n");
    }
    #[test]
    fn dry_and_applied_share_one_data_shape() {
        let review = json!({"changes": [], "skipped": []});
        let skipped = vec!["mouse.speed: Changed later.".to_owned()];
        let dry = review_data(true, false, review.clone(), None, &skipped, 2);
        let applied = review_data(
            false,
            true,
            review,
            Some(json!({"id": "run-1", "status": "verified"})),
            &skipped,
            2,
        );
        let keys = |v: &Value| {
            let mut keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
            keys.sort();
            keys
        };
        assert_eq!(keys(&dry), keys(&applied));
        assert_eq!(dry["dryRun"], true);
        assert_eq!(dry["applied"], false);
        assert!(dry["run"].is_null());
        assert!(dry["review"].is_object());
        assert_eq!(applied["dryRun"], false);
        assert_eq!(applied["applied"], true);
        assert_eq!(applied["run"]["id"], "run-1");
        assert!(applied["review"].is_object());
        for data in [&dry, &applied] {
            assert_eq!(data["skipped"], json!(skipped));
            assert_eq!(data["counts"], json!({"changes": 2, "skipped": 1}));
        }
    }
    #[test]
    fn profile_list_templates_include_counts() {
        let direct = catalog::entries()
            .iter()
            .filter(|e| e.kind == "direct")
            .count();
        for fa in [false, true] {
            let list = profile_list(&[], fa);
            let rows = list.as_array().unwrap();
            assert_eq!(rows.len(), 3);
            assert!(rows.iter().all(|r| r["template"] == true));
            let counts: Vec<_> = rows.iter().map(|r| r["count"].as_u64().unwrap()).collect();
            assert_eq!(counts, [3, 2, direct as u64]);
        }
        let english = profile_list(&[], false);
        let names: Vec<_> = english
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["Presentation", "Silent study", "Daily work"]);
        // A saved profile shadows its template and keeps its own count.
        let saved = [Profile {
            name: "Presentation".into(),
            settings: vec![Setting {
                id: "mouse.speed".into(),
                target: "user".into(),
                value: json!(7),
            }],
        }];
        let list = profile_list(&saved, false);
        let rows = list.as_array().unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["name"], "Presentation");
        assert_eq!(rows[0]["count"], 1);
        assert_eq!(rows[0]["template"], false);
        assert_eq!(
            rows.iter().filter(|r| r["name"] == "Presentation").count(),
            1
        );
    }
    #[test]
    fn parse_errors_honor_json_but_help_and_version_stay_text() {
        let argv = |args: &[&str]| args.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(argv_requests_json(&argv(&["rustdeck", "--json", "bogus"])));
        assert!(argv_requests_json(&argv(&[
            "rustdeck",
            "set",
            "mouse.speed",
            "7",
            "--json"
        ])));
        assert!(!argv_requests_json(&argv(&["rustdeck", "controls"])));
        // After "--" the token is a positional value, not the flag.
        assert!(!argv_requests_json(&argv(&[
            "rustdeck", "search", "--", "--json"
        ])));

        let args = argv(&["rustdeck", "--json", "bogus"]);
        let error = Options::try_parse_from(&args).unwrap_err();
        let envelope = parse_error_envelope(&args, &error).unwrap();
        assert_eq!(envelope["ok"], false);
        assert_eq!(envelope["code"], 2);
        assert!(envelope["data"].is_null());
        assert!(envelope["error"].as_str().unwrap().contains("bogus"));

        // Without --json the clap text is printed instead.
        let args = argv(&["rustdeck", "bogus"]);
        let error = Options::try_parse_from(&args).unwrap_err();
        assert!(parse_error_envelope(&args, &error).is_none());

        // --help/--version keep clap text even when --json is present.
        for flag in ["--help", "--version"] {
            let args = argv(&["rustdeck", "--json", flag]);
            let error = Options::try_parse_from(&args).unwrap_err();
            assert!(parse_error_envelope(&args, &error).is_none(), "{flag}");
        }
    }
    #[test]
    fn only_supported_control_kinds_are_advertised() {
        assert!(input_for("unknown.id").is_none());
        assert!(input_for("info.display").is_none());
        assert_eq!(input_for("audio.mute").unwrap()["type"], "boolean");
        assert_eq!(input_for("mouse.speed").unwrap()["type"], "integer");
        assert_eq!(input_for("mouse.lines").unwrap()["type"], "integer_or_page");
    }
    struct BrokenWriter;
    impl Write for BrokenWriter {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "broken pipe"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    #[test]
    fn stdout_failure_after_side_effect_is_code_6_with_data() {
        let data = review_data(
            false,
            true,
            json!({"changes": []}),
            Some(json!({"id": "run-1", "status": "verified"})),
            &[],
            1,
        );
        let error = show_after_side_effect_to(
            &mut BrokenWriter,
            true,
            0,
            data.clone(),
            None,
            "The apply completed and its run was recorded",
            false,
        )
        .unwrap_err();
        assert_eq!(error.code, 6);
        assert!(error.message.contains("stdout failed"), "{}", error.message);
        assert!(
            error.message.contains("side effect already happened"),
            "{}",
            error.message
        );
        // The envelope data still contains the recorded run.
        assert_eq!(error.data, data);
        assert_eq!(error.data["run"]["id"], "run-1");
        // Same construction for an accepted Open launch result.
        let open = json!({"requestAccepted": true, "route": "devices/mouse"});
        let error = show_after_side_effect_to(
            &mut BrokenWriter,
            false,
            0,
            open.clone(),
            None,
            "Windows Settings was asked to open the page",
            false,
        )
        .unwrap_err();
        assert_eq!(error.code, 6);
        assert_eq!(error.data, open);
        // A working writer is unaffected.
        let mut buffer = Vec::new();
        show_after_side_effect_to(&mut buffer, true, 0, data, None, "Done.", false).unwrap();
        let parsed: Value = serde_json::from_slice(&buffer).unwrap();
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["data"]["run"]["id"], "run-1");
    }

    #[test]
    fn persian_and_arabic_indic_digits_parse_as_numbers() {
        // Set values: Persian ۰-۹ and Arabic-Indic ٠-٩, mixed with ASCII.
        assert_eq!(
            setting_value("mouse.speed", "۱۲", false).unwrap(),
            json!(12)
        );
        assert_eq!(
            setting_value("mouse.speed", "١٢", false).unwrap(),
            json!(12)
        );
        assert_eq!(
            setting_value("audio.volume", "۵0", true).unwrap(),
            json!(50)
        );
        // Line counts.
        assert_eq!(
            setting_value("mouse.lines", "۳", false).unwrap(),
            json!({"mode":"lines","count":3})
        );
        assert_eq!(
            setting_value("mouse.lines", "٣", true).unwrap(),
            json!({"mode":"lines","count":3})
        );
        // Out-of-range and non-numeric input still fail in either script.
        assert!(setting_value("audio.volume", "۱۰۱", false).is_err());
        assert!(setting_value("mouse.speed", "۱٫۵", false).is_err());
        assert!(setting_value("mouse.lines", "٤٢٩٤٩٦٧٢٩٥", false).is_err());
        // Map references: output:۱ is output:1, and the two spellings
        // duplicate each other instead of mapping twice.
        let outputs = [
            Output {
                id: "A".into(),
                name: "Same".into(),
                default: false,
            },
            Output {
                id: "B".into(),
                name: "Same".into(),
                default: true,
            },
        ];
        let mut settings = [Setting {
            id: "audio.volume".into(),
            target: "output:1".into(),
            value: json!(32),
        }];
        assert!(resolve(&mut settings, &outputs, &["output:۱=A".into()], false).unwrap());
        assert_eq!(settings[0].target, "A");
        let mut settings = [Setting {
            id: "audio.volume".into(),
            target: "output:1".into(),
            value: json!(32),
        }];
        assert!(
            resolve(
                &mut settings,
                &outputs,
                &["output:1=A".into(), "output:١=B".into()],
                false
            )
            .is_err()
        );
        // Endpoint ids and run ids retyped with Persian digits.
        let digit_output = [Output {
            id: "dev-2".into(),
            name: "Speakers".into(),
            default: true,
        }];
        assert_eq!(
            target("audio.volume", Some("dev-۲"), &digit_output, false).unwrap(),
            "dev-2"
        );
        assert_eq!(digits_to_ascii("a۱b٢c3"), "a1b2c3");
    }
    #[test]
    fn fa_errors_are_persian_with_same_code_and_envelope() {
        // CLI-generated error, both languages, same typed code.
        let en = setting_value("mouse.speed", "x", false).unwrap_err();
        let fa = setting_value("mouse.speed", "x", true).unwrap_err();
        assert_eq!(en.code, 2);
        assert_eq!(fa.code, en.code);
        assert!(fa.message.starts_with("2: "), "{}", fa.message);
        assert!(
            fa.message
                .chars()
                .any(|c| ('\u{0600}'..='\u{06ff}').contains(&c)),
            "{}",
            fa.message
        );
        // The envelope shape is unchanged; only the error text differs.
        let envelope = envelope(fa.code, fa.data.clone(), Some(fa.message.clone()));
        assert_eq!(envelope["ok"], false);
        assert_eq!(envelope["code"], 2);
        assert!(envelope["data"].is_null());
        assert_eq!(envelope["error"], fa.message);
        assert_eq!(envelope.as_object().unwrap().len(), 4);
        // Dispatch-level: --fa localizes, exit code stays 2.
        let cli = Options::try_parse_from(["rustdeck", "--fa", "open", "cmd.exe"]).unwrap();
        let error = dispatch(cli).unwrap_err();
        assert_eq!(error.code, 2);
        assert!(error.message.contains("ناشناخته"), "{}", error.message);
        // Internal-layer messages localize at the boundary, prefix and
        // interpolated id preserved; unknown provider text is untouched.
        assert_eq!(
            localize_message("2: Invalid value for mouse.speed."),
            "2: مقدار نامعتبر برای mouse.speed است."
        );
        assert_eq!(
            localize_message("2: History entry does not exist."),
            "2: این ورودی در تاریخچه وجود ندارد."
        );
        assert_eq!(
            localize_message("mouse.speed: Changed later. Kept 12."),
            "mouse.speed: بعداً تغییر کرده است. مقدار 12 نگه داشته شد."
        );
        assert_eq!(
            localize_message("3: Some provider detail 0x80070005"),
            "3: Some provider detail 0x80070005"
        );
        // Applied-outcome and confirmation-adjacent messages.
        let skipped = vec!["x".to_owned()];
        assert!(
            AppliedOutcome::Partial
                .error_message(&skipped, true)
                .unwrap()
                .starts_with("5: فقط")
        );
        assert!(
            AppliedOutcome::Failed
                .error_message(&[], true)
                .unwrap()
                .starts_with("3: هیچ")
        );
        // Parse errors under --fa --json keep the envelope and code 2,
        // with a Persian lead line and clap's detail preserved.
        let args: Vec<String> = ["rustdeck", "--fa", "--json", "bogus"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let error = Options::try_parse_from(&args).unwrap_err();
        let envelope = parse_error_envelope(&args, &error).unwrap();
        assert_eq!(envelope["code"], 2);
        let text = envelope["error"].as_str().unwrap();
        assert!(text.starts_with("2: ورودی نامعتبر است."), "{text}");
        assert!(text.contains("bogus"), "{text}");
    }
}
