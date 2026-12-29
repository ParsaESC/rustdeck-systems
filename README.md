# RustDeck Systems

[![Windows x64](https://github.com/justbehrad/rustdeck-systems/actions/workflows/windows.yml/badge.svg)](https://github.com/justbehrad/rustdeck-systems/actions/workflows/windows.yml)
[Downloads](https://github.com/justbehrad/rustdeck-systems/releases) · [RustyFiles add-on](docs/addon.md) · [Coverage](docs/coverage.md) · [QA](docs/qa.md) · [Contribute](CONTRIBUTING.md)

Review Windows settings in English or Persian. Compare a draft with live values, apply selected changes and check which ones can still be undone. An experimental, unsigned Windows 11 x64 desktop app with a Rust engine, a native WPF view and a command line.

![Three changes under review in Devices](docs/screenshots/mouse-review.png)

## Start here

1. Download the **portable-x64** ZIP from Releases. Compare its SHA-256 with the published SHA256SUMS.txt. Extract the entire archive and open **rustdeck.exe** as a standard user.
2. Press **Ctrl+K** and search for a setting. Try **Pointer speed**. Adjust it, open **Review changes** and compare the values. **Discard** cancels the draft. **Apply** changes Windows.
3. Save a profile, pin a control or review a previous run under **History**. A later external change can make a restore unsafe. Check the current value before proceeding.

نسخهٔ قابل‌حمل را از بخش Releases بگیرید و همهٔ فایل‌ها را در یک پوشه استخراج کنید. برنامه را با rustdeck.exe اجرا کنید. در Preferences زبان فارسی را انتخاب کنید. با Ctrl+K عبارتی مثل «ماوس» را جست‌وجو کنید. پیش از اعمال، تغییرها را مرور کنید. برای بازگرداندن موارد مجاز به تاریخچه بروید.

![Persian light mode](docs/screenshots/home-fa-light.png)

### What you can change

- Pointer speed, Ctrl to locate, hiding the pointer while typing, vertical and horizontal scrolling.
- Keyboard repeat delay, repeat rate and access key cues.
- Volume and mute for an audio output identified by its endpoint.
- Other entries offer read-only details or open Windows Settings. See the [route matrix](docs/coverage.md) for all 219 entries. Some destinations require particular hardware or Windows editions.

### Network and appearance

**Network & internet** has adapter information, addressing, live traffic, tests and links to Windows configuration. The optional DNS test resolves www.microsoft.com through Windows. The HTTPS test requests Microsoft headers. The download test retrieves a 5 MB sample from speed.cloudflare.com. These services can see requests and source addresses. Data charges may apply.

**Preferences → Window material** includes Solid, Mica, Acrylic and Liquid glass. Automatic uses the host appearance when available and otherwise requests Mica. Liquid glass processes desktop imagery locally on the GPU and can exclude the window from screen recordings. Availability depends on Windows, graphics support and accessibility preferences.

### Console

Use PowerShell from the extracted portable folder. The console and GUI share validation, storage and write checks.

```powershell
.\rustdeck.com search 'mouse speed' --json
.\rustdeck.com search 'ماوس' --fa
.\rustdeck.com get mouse.speed
.\rustdeck.com set mouse.speed 7 --dry-run
.\rustdeck.com history --json
.\rustdeck.com --help
```

Write commands require an explicit `--apply`. Review the dry run first. Some audio changes also require interactive confirmation.

### Data and removal

Local data lives under `%LOCALAPPDATA%\ControlSurface\v1`. Back up this directory with RustDeck closed. History is needed for undo. To remove the portable build, close the app and delete its extracted folder. Removing the program leaves settings, history, exports and intentional Windows changes in place. Review undo before clearing history. Use Preferences for deliberate local data removal.

## Build from source

Use Windows 11 x64, PowerShell 7, .NET Framework 4.8 with its built-in x64 C# compiler and WPF, rustup and x64 MinGW GNU windres on PATH. Local checks used Rust 1.100.1 and windres 2.36.1. The build script compiles the view DLL, embeds the manifest and icon and copies the fonts.

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu --force-non-host --profile minimal --component rustfmt,clippy
rustup override set stable-x86_64-pc-windows-gnu
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
./packaging/package.ps1 -SkipBuild
./packaging/test-addon.ps1
./target/release/rustdeck.exe
```

See [engineering decisions](docs/decisions.md) and [the add-on guide](docs/addon.md) for the architecture, separate RustyFiles theme and isolated store testing. Tagged builds publish the three ZIPs and checksums from GitHub Actions. A release does not confer store approval.

## License

[MIT](LICENSE) for original project code. [Third-party notices](NOTICE.md) cover the vendored renderer, fonts and other dependencies. RustDeck Systems is an independent working name. No trademark clearance or endorsement by RustyFiles, Microsoft or the Rust Foundation is claimed.
