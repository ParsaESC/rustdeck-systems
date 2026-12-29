# RustyFiles add-on and theme

RustDeck runs in its own window. RustyFiles manages the versioned program directory and launches the same Windows application as the portable package. The matching RustDeck theme changes the host palette separately. It requests the host's glass backdrop when applied.

## Try the local packages

Use PowerShell 7 from the repository root on Windows 11 x64. Build once using the toolchain in the README. If the GNU toolchain has a custom name, pass it with `-Toolchain`.

```powershell
./packaging/package.ps1
./packaging/test-addon.ps1
```

The second command verifies both local manifests, archive sizes, SHA-256 values, ZIP layouts and each member against the local build and assets. It unpacks only the RustDeck add-on under a random temporary root, supplies a solid dark appearance and starts the program twice. One run receives the host's theme and language arguments. The second uses the directly launched executable and the relative appearance path. Both checks require a responsive RustDeck window, a disposable data file and a clean exit. The script also checks that `--uninstall` exits, then removes its own temporary directory. It never requests Apply or runs any online tests.

The local catalogs contain absolute paths. Regenerate them with `./packaging/package.ps1 -SkipBuild` after moving a build; `-SkipBuild` only accepts binaries whose build stamp matches the current clean commit, so rebuild without it after changing code. The add-on ZIP contains `rustdeck.exe` and its runtime files at the archive root. The theme ZIP has a top-level `theme.toml`. Neither requires administrative installation.

## Open an isolated store

To try the actual RustyFiles installer, use the explicit interactive option.

```powershell
./packaging/test-addon.ps1 -OpenStore
```

By default this starts `%LOCALAPPDATA%\rustyfiles\current\rustyfiles.exe`. Supply `-RustyFiles 'C:\path to\rustyfiles.exe'` for another install. In the test window open **Settings › Add-ons › Add-on store**, choose **RustDeck Systems**, then **Install** and **Open**. The store's theme list also contains **RustDeck**. The launcher prints the disposable directory. Close both programs before removing that directory.

The interactive copy uses separate configuration, local app data, manifests and instance identifiers. The running Windows account and network are still real. The host can contact other services. Applying any controls in RustDeck changes Windows for the current account. Use a disposable VM for write, undo, upgrade and removal tests.

## Appearance and privacy

With Automatic selected, the application follows the version 1 appearance snapshot in `RUSTYFILES_LOOK`. A direct launch from `addons\rustdeck\<version>\rustdeck.exe` can also find `addons\look.json`. Changes arrive via a directory watcher. A malformed replacement leaves the previous valid appearance in place. Windows high contrast and reduced effects take precedence. The optional HyperGlass renderer processes the desktop locally and may prevent the window appearing in recordings.

Local adapter readings and bandwidth counters do not require a remote test. Online connection tests are user initiated and can expose the public IP address to the chosen service. See the in-app test description before running one. Profiles, settings and history ordinarily remain under `%LOCALAPPDATA%\ControlSurface\v1`. Removing the add-on leaves those data, exports and intentional Windows changes in place. Use **History** to review eligible restores and **Preferences** to remove local application data.

## Distribution status

The project provides an experimental local catalog. The local manifest uses absolute paths for testing. A public listing uses the tagged CI release asset and its digest, and requires separate review by RustyFiles maintainers. Original project code is MIT licensed. The Windows ZIP includes third-party notices, the MIT license for rf-glass and the Vazirmatn font license.

The packaging and isolation conventions follow the [RustyFiles add-on guide](https://github.com/gelenmedya/rustyfiles/blob/c1ab2b20ab9bc84a605d16b66c42650d6d60124e/docs/addons.md), [appearance contract](https://github.com/gelenmedya/rustyfiles/blob/c1ab2b20ab9bc84a605d16b66c42650d6d60124e/docs/addons/look.md), [test-copy guide](https://github.com/gelenmedya/rustyfiles/blob/c1ab2b20ab9bc84a605d16b66c42650d6d60124e/docs/contributing/testing.md) and [theme guide](https://github.com/gelenmedya/rustyfiles/blob/c1ab2b20ab9bc84a605d16b66c42650d6d60124e/docs/themes.md).
