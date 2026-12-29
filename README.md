# RustDeck Systems

[![Windows x64](https://github.com/justbehrad/rustdeck-systems/actions/workflows/windows.yml/badge.svg)](https://github.com/justbehrad/rustdeck-systems/actions/workflows/windows.yml)
[Downloads](https://github.com/justbehrad/rustdeck-systems/releases) · [RustyFiles add-on](docs/addon.md) · [Coverage](docs/coverage.md) · [QA](docs/qa.md) · [Contribute](CONTRIBUTING.md)

Review Windows settings in English or Persian. Compare a draft with live values, apply selected changes and check which ones can still be undone. An experimental, unsigned Windows 11 x64 desktop app with a Rust engine, a native WPF view and a command line.

![Three changes under review in Devices](docs/screenshots/mouse-review.png)

## Start here

1. Download the **portable-x64** ZIP from Releases. The binaries are **unsigned** — there is no Authenticode certificate, so Windows SmartScreen may warn. What you can verify is provenance: tagged release ZIPs carry a GitHub build-provenance attestation tying them to this repository and workflow. With the [GitHub CLI](https://cli.github.com/):

   ```powershell
   gh attestation verify .\RustDeck-Systems-<version>-portable-x64.zip --repo justbehrad/rustdeck-systems
   ```

   Comparing the SHA-256 with the published SHA256SUMS.txt only catches a corrupted or truncated download; both files come from the same release, so it does not prove who built the ZIP. Extract the entire archive — it unpacks into a single `RustDeck-Systems-<version>` folder — and open **rustdeck.exe** inside it as a standard user. The GUI loads its unsigned view DLL from beside the executable by absolute path and restricts native DLL search to the application directory and System32 (never the current directory or PATH), but that cannot protect a folder someone else can write to: anyone with write access to the extracted folder could replace the DLL. Keep the portable folder somewhere only you can modify.
2. Open **Home → All controls** for the 39 direct settings or press **Ctrl+K** and search for a setting. Try **Pointer speed**. Adjust it, open **Review changes** and compare the values. **Discard** cancels the draft. **Apply** changes Windows.
3. Save a profile, pin a control or review a previous run under **History**. A later external change can make a restore unsafe. Check the current value before proceeding.

Switch languages in **Preferences**. The layout mirrors for right-to-left input. [Persian quick start](docs/fa-IR.md) · [Contributor agent guide](AGENTS.md)

![Persian light mode](docs/screenshots/home-fa-light.png)

### What you can change

| Area | Direct controls | Examples |
|---|---:|---|
| Devices | 15 | Pointer speed, ClickLock, hover time, wheel behavior, keyboard repeat and cues |
| Audio | 2 | Volume and mute for a selected output |
| Accessibility | 6 | Caret width, focus borders, animation preference, message duration |
| Personalization | 9 | Menu delay, tooltips, list scrolling and shadows in compatible applications |
| System | 6 | Window arrangement, dragging, snap resizing and system beep |
| Display | 1 | Font smoothing |

The [route matrix](docs/coverage.md) lists all 248 entries, including read-only details, manual paths and links to Windows Settings. Some destinations depend on hardware or Windows edition. Windows controls default app selection. Individual snap behaviors depend on window arrangement being enabled.

![All controls with the category selector](docs/screenshots/all-controls.png)

### Network and appearance

**Network & internet** includes local adapter health, IP and DNS information, a transfer-time calculator and a traffic graph. Start monitoring to compare upload and download, switch units or time ranges, pause, reset or copy samples as CSV. Usage alerts are advisory and count only monitored traffic. Windows handles changes to connections, DNS and proxy settings.

![Connection checks and network navigation](docs/screenshots/connection-tests.png)

The optional DNS test resolves www.microsoft.com through Windows. The HTTPS test requests Microsoft headers. The download test retrieves a 5 MB sample from speed.cloudflare.com. These services can see requests and source addresses. Data charges may apply.

**Preferences → Window material** includes Solid, Mica, Acrylic and Liquid glass. Automatic uses the host appearance when available and otherwise requests Mica. Liquid glass processes desktop imagery locally on the GPU and can exclude the window from screen recordings. Availability depends on Windows, graphics support and accessibility preferences.

### Console

Use PowerShell from the extracted portable folder. The console and GUI share validation, storage and write checks.

```powershell
.\rustdeck.com controls --json
.\rustdeck.com search 'mouse speed' --json
.\rustdeck.com search 'mouse' --fa
.\rustdeck.com get mouse.speed
.\rustdeck.com set mouse.speed 7 --dry-run
.\rustdeck.com history --json
.\rustdeck.com --help
```

Every command accepts the global `--json` (one structured envelope on stdout) and `--fa` (Persian catalog names, paths and error messages; Persian and Arabic-Indic digits are accepted in numeric input) flags:

| Command | What it does |
|---|---|
| `controls` | List directly editable settings and input types without reading this computer |
| `search <query>` | Search local English and Persian settings; never reads hardware |
| `get <id> [--output <endpoint-id>]` | Read a live value by ID |
| `outputs` | List connected audio outputs and their exact endpoint IDs |
| `set <id> <value> [--output <endpoint-id>] [--dry-run\|--apply]` | Review one change; `true`/`false` for a switch, `page` for full-page scrolling |
| `profile list` | List saved profiles and built-in templates |
| `profile apply <name> [--map "output:1=<endpoint-id>"] [--dry-run\|--apply]` | Review a saved profile or built-in template; `--map` binds a portable output for this run |
| `history` | List local runs, newest first |
| `undo <run-id> [--dry-run\|--apply]` | Review restoring verified changes that are still safe to undo |
| `open <route>` | Ask Windows to open a catalog route, for example `devices/mouse` |

Write commands require an explicit `--apply` (`--dry-run` is the default review). Review the dry run first. Some audio changes also require interactive confirmation.

With `--json`, every command prints one envelope on stdout: `{"ok":bool,"code":int,"data":...,"error":null|string}`, where `code` is the exit code and `ok` means `code` is 0; parse errors use the same envelope (help and version stay plain text). Dry runs and applied runs share one `data` shape with `dryRun`, `applied`, `review`, `run`, `skipped` and `counts`. Exit codes: 0 success, 1 general failure, 2 usage, 3 unavailable, 4 conflict or skipped review items, 5 partial/uncertain write or applied-with-skipped, 6 the side effect happened but writing the result to stdout failed (do not retry blindly).

### Data and removal

Local data lives under `%LOCALAPPDATA%\ControlSurface\v1`. Back up this directory with RustDeck closed. History is needed for undo. To remove the portable build, close the app and delete its extracted folder. Removing the program leaves settings, history, exports and intentional Windows changes in place. Review undo before clearing history. Use Preferences for deliberate local data removal.

## Build from source

Use Windows 11 x64, PowerShell 7, .NET Framework 4.8 with its built-in x64 C# compiler and WPF, rustup and x64 MinGW GNU windres on PATH. Local checks used Rust 1.100.1 and windres 2.36.1. The build script compiles the view DLL, embeds the manifest and icon and copies the fonts.

```powershell
rustup toolchain install 1.100.1-x86_64-pc-windows-gnu --force-non-host --profile minimal --component rustfmt,clippy
rustup override set 1.100.1-x86_64-pc-windows-gnu
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
./packaging/package.ps1 -SkipBuild
./packaging/test-addon.ps1
./target/release/rustdeck.exe
```

`package.ps1` stamps each build with the commit and binary hashes; `-SkipBuild` refuses to package binaries whose stamp does not match the current clean HEAD, so run it once without `-SkipBuild` after changing code. See [engineering decisions](docs/decisions.md) and [the add-on guide](docs/addon.md) for the architecture, separate RustyFiles theme and isolated store testing. Tagged builds publish the three ZIPs and checksums from GitHub Actions, with a build-provenance attestation for each ZIP; the binaries remain unsigned. A release does not confer store approval.

## License

[MIT](LICENSE) for original project code. [Third-party notices](NOTICE.md) cover the vendored renderer, fonts and other dependencies. RustDeck Systems is an independent working name. No trademark clearance or endorsement by RustyFiles, Microsoft or the Rust Foundation is claimed.
