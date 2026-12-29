#requires -Version 7.0
[CmdletBinding()]
param(
    [string] $Toolchain = '1.100.1-x86_64-pc-windows-gnu',
    [switch] $SkipBuild
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = (Get-Item -LiteralPath $PSScriptRoot).Parent.FullName
Push-Location -LiteralPath $root
$staging = $null
try {
    $metadata = rustup run $Toolchain cargo metadata --locked --format-version 1 --no-deps | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Cargo metadata failed.' }
    $version = ($metadata.packages | Where-Object name -eq rustdeck).version
    if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Invalid release version.' }
    $release = Join-Path $metadata.target_directory 'release'
    $dest = Join-Path $root 'dist'

    # A build stamp ties the binaries in target/release to the commit that
    # produced them. -SkipBuild refuses to package anything the stamp does
    # not vouch for, so a stale binary cannot ship under a new version.
    $stampPath = Join-Path $release '.rustdeck-build-stamp.json'
    $binaryNames = @('rustdeck.exe', 'RustDeck.View.dll', 'rustdeck-console.exe')
    function Get-HeadCommit {
        $commit = git -C $root rev-parse HEAD 2>$null
        if ($LASTEXITCODE -ne 0 -or $commit -notmatch '^[0-9a-f]{40}$') { return $null }
        return $commit
    }
    function Get-BinaryHashes {
        $hashes = [ordered]@{}
        foreach ($name in $binaryNames) {
            $path = Join-Path $release $name
            if (-not (Test-Path -LiteralPath $path)) { throw "Missing build output $name. Run without -SkipBuild." }
            $hashes[$name] = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
        }
        return $hashes
    }
    if (-not $SkipBuild) {
        rustup run $Toolchain cargo build --workspace --release --locked
        if ($LASTEXITCODE -ne 0) { throw 'Release build failed.' }
        $dirty = git -C $root status --porcelain --untracked-files=no 2>$null
        [ordered]@{
            commit = Get-HeadCommit
            dirty = [bool] $dirty
            toolchain = $Toolchain
            builtUtc = [DateTime]::UtcNow.ToString('o')
            binaries = Get-BinaryHashes
        } | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $stampPath -Encoding utf8NoBOM
    } else {
        if (-not (Test-Path -LiteralPath $stampPath)) {
            throw 'No build stamp found. Run packaging/package.ps1 without -SkipBuild first.'
        }
        $stamp = Get-Content -LiteralPath $stampPath -Raw | ConvertFrom-Json
        $head = Get-HeadCommit
        if ($null -eq $head) { throw 'Cannot read the current commit to verify the build stamp.' }
        if ($stamp.commit -ne $head) {
            throw "Build stamp is for commit $($stamp.commit), not HEAD $head. Rebuild without -SkipBuild."
        }
        if ($stamp.dirty) { throw 'Binaries were built from a dirty tree. Rebuild from a clean tree without -SkipBuild.' }
        $dirtyNow = git -C $root status --porcelain --untracked-files=no 2>$null
        if ($dirtyNow) { throw 'Working tree has uncommitted changes the stamped binaries do not contain. Commit or rebuild without -SkipBuild.' }
        $current = Get-BinaryHashes
        foreach ($name in $binaryNames) {
            if ($stamp.binaries.$name -ne $current[$name]) {
                throw "$name changed since the stamped build. Rebuild without -SkipBuild."
            }
        }
    }
    & (Join-Path $PSScriptRoot 'notices.ps1') -Toolchain $Toolchain -Check

    # Build into a fresh staging directory and swap it into dist only when
    # every archive verified, so a failed run leaves the previous dist
    # intact and no ZIP from an older version can leak into a release.
    $staging = Join-Path $root ('.dist-staging-' + [guid]::NewGuid().ToString('N'))
    [void] [IO.Directory]::CreateDirectory($staging)

    function New-DeckArchive([string] $Name, [Collections.IDictionary] $Files) {
        $path = Join-Path $staging $Name
        # Zip entries use forward slashes even on Windows.
        $stream = [IO.File]::Open($path, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
        try {
            $archive = [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Create, $true)
            try {
                foreach ($entry in $Files.GetEnumerator()) {
                    $file = Get-Item -LiteralPath $entry.Value
                    if ($file.Length -le 0) { throw "Empty package asset $file" }
                    [void] [IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                        $archive, $file.FullName, $entry.Key, [IO.Compression.CompressionLevel]::Optimal)
                }
            } finally { $archive.Dispose() }
        } finally { $stream.Dispose() }
        $check = [IO.Compression.ZipFile]::OpenRead($path)
        try {
            if ($check.Entries.Count -ne $Files.Count) { throw "Unexpected ZIP layout in $Name" }
            foreach ($key in $Files.Keys) {
                if ($null -eq $check.GetEntry($key)) { throw "$Name is missing $key" }
            }
        } finally { $check.Dispose() }
        $result = Get-Item -LiteralPath $path
        return [ordered]@{
            # The catalog points at the final dist location, not staging.
            url = Join-Path $dest $Name
            sha256 = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
            size = $result.Length
        }
    }

    $files = [ordered]@{
        'rustdeck.exe' = Join-Path $release 'rustdeck.exe'
        'RustDeck.View.dll' = Join-Path $release 'RustDeck.View.dll'
        'LICENSE' = Join-Path $root 'LICENSE'
        'NOTICE.md' = Join-Path $root 'NOTICE.md'
        'rf-glass-LICENSE.txt' = Join-Path $root 'vendor/rf-glass/LICENSE'
        'fonts/OFL.txt' = Join-Path $root 'assets/fonts/OFL.txt'
        'fonts/Vazirmatn-Regular.ttf' = Join-Path $root 'assets/fonts/Vazirmatn-Regular.ttf'
        'fonts/Vazirmatn-SemiBold.ttf' = Join-Path $root 'assets/fonts/Vazirmatn-SemiBold.ttf'
    }
    $addon = New-DeckArchive "rustdeck-$version-x64.zip" $files
    $files['rustdeck.com'] = Join-Path $release 'rustdeck-console.exe'
    $files['README.md'] = Join-Path $root 'README.md'
    # The portable ZIP extracts into one versioned folder so its files never
    # scatter into the download directory. The add-on ZIP keeps rustdeck.exe
    # at its root because the host expects that layout.
    $wrapper = "RustDeck-Systems-$version"
    $portableFiles = [ordered]@{}
    foreach ($entry in $files.GetEnumerator()) { $portableFiles["$wrapper/$($entry.Key)"] = $entry.Value }
    $portable = New-DeckArchive "RustDeck-Systems-$version-portable-x64.zip" $portableFiles
    $theme = New-DeckArchive "RustDeck-Theme-$version.zip" ([ordered]@{
        'theme.toml' = Join-Path $PSScriptRoot 'RustDeck/theme.toml'
    })

    # Local-only catalog for the RustyFiles test configuration. Regenerate after moving the ZIP.
    $entry = [ordered]@{
        id = 'rustdeck'
        name = 'RustDeck Systems'
        version = $version
        license = 'MIT'
        source = 'https://github.com/justbehrad/rustdeck-systems'
        by = 'community'
        author = 'justbehrad'
        experimental = $true
        files = @{ x64 = $addon }
        summary = 'Review, apply and selectively restore Windows settings.'
        description = 'Local by default. User-initiated internet tests expose the public IP address to the test service. Windows changes require approval. Glass processes the desktop locally and can hide this window in recordings.'
        usage = 'Open Preferences in the sidebar. Review undo in History. Removal retains Windows changes and local data under %LOCALAPPDATA%\ControlSurface\v1.'
    }
    @{ addons = @($entry) } | ConvertTo-Json -Depth 8 |
        Set-Content -LiteralPath (Join-Path $staging 'local-addons.json') -Encoding utf8NoBOM
    $themeEntry = [ordered]@{
        id = 'rustdeck'
        name = 'RustDeck'
        version = $version
        by = 'community'
        author = 'RustDeck Systems'
        colors = @('#161719', '#242629', '#FF8850')
        description = 'Warm orange controls on dark graphite or light surfaces. Uses the RustyFiles glass backdrop.'
        file = $theme
    }
    @{ themes = @($themeEntry) } | ConvertTo-Json -Depth 6 |
        Set-Content -LiteralPath (Join-Path $staging 'local-themes.json') -Encoding utf8NoBOM
    @($portable, $addon, $theme) | ForEach-Object {
        '{0}  {1}' -f $_.sha256, [IO.Path]::GetFileName($_.url)
    } | Set-Content -LiteralPath (Join-Path $staging 'SHA256SUMS.txt') -Encoding ascii

    # Atomic swap: rename the old dist aside, rename staging into place,
    # then delete the old copy. A crash between renames leaves one complete
    # directory or the other, never a half-written mix.
    $previous = $null
    if (Test-Path -LiteralPath $dest) {
        $previous = Join-Path $root ('.dist-previous-' + [guid]::NewGuid().ToString('N'))
        [IO.Directory]::Move($dest, $previous)
    }
    try {
        [IO.Directory]::Move($staging, $dest)
        $staging = $null
    } catch {
        if ($null -ne $previous -and -not (Test-Path -LiteralPath $dest)) {
            [IO.Directory]::Move($previous, $dest)
            $previous = $null
        }
        throw
    }
    if ($null -ne $previous) { Remove-Item -LiteralPath $previous -Recurse -Force }
    Get-Content -LiteralPath (Join-Path $dest 'SHA256SUMS.txt')
} finally {
    if ($null -ne $staging -and (Test-Path -LiteralPath $staging)) {
        Remove-Item -LiteralPath $staging -Recurse -Force
    }
    Pop-Location
}
