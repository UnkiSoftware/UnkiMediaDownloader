param([string] $Mode = '')

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$target = Join-Path $root 'src-tauri\target'
$launcherData = Join-Path $target 'launcher'
$appPath = Join-Path $target 'release\UnkiMediaDownloader.exe'
$stamp = Join-Path $launcherData 'release.json'
$mutex = $null
$locked = $false
$handshake = $null

function Get-InputFingerprint {
    $names = [System.Collections.Generic.List[string]]::new()
    foreach ($name in @('package.json', 'package-lock.json', 'vite.config.ts', 'tsconfig.json', 'src-tauri\Cargo.toml', 'src-tauri\Cargo.lock', 'src-tauri\build.rs', 'src-tauri\tauri.conf.json')) {
        $names.Add($name)
    }
    foreach ($name in @('.npmrc', '.cargo\config.toml', '.cargo\config', 'rust-toolchain.toml', 'rust-toolchain', 'src-tauri\tauri.windows.conf.json', 'src-tauri\rust-toolchain.toml', 'src-tauri\rust-toolchain', 'src-tauri\.cargo\config.toml', 'src-tauri\.cargo\config')) {
        if (Test-Path -LiteralPath (Join-Path $root $name) -PathType Leaf) { $names.Add($name) }
    }
    foreach ($name in @('src', 'src-tauri\src', 'src-tauri\capabilities', 'src-tauri\icons')) {
        Get-ChildItem -LiteralPath (Join-Path $root $name) -Recurse -File -Force | ForEach-Object {
            $names.Add($_.FullName.Substring($root.Length + 1))
        }
    }
    $names.Sort([StringComparer]::Ordinal)
    $lines = foreach ($name in $names) {
        '{0} {1}' -f (Get-FileHash -LiteralPath (Join-Path $root $name) -Algorithm SHA256).Hash, $name
    }
    Get-StringHash ($lines -join "`n")
}

function Get-StringHash([string] $Text) {
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try { [BitConverter]::ToString($sha.ComputeHash([System.Text.Encoding]::UTF8.GetBytes($Text))).Replace('-', '') }
    finally { $sha.Dispose() }
}

function Assert-WebView {
    $client = 'Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
    foreach ($registryPath in @("HKLM:\SOFTWARE\WOW6432Node\$client", "HKLM:\SOFTWARE\$client", "HKCU:\Software\$client")) {
        $entry = Get-ItemProperty -LiteralPath $registryPath -Name pv -ErrorAction SilentlyContinue
        if ($entry -and $entry.pv -and $entry.pv -ne '0.0.0.0') { return }
    }
    throw 'Microsoft Edge WebView2 Runtime was not detected. Install the Evergreen WebView2 Runtime and try again.'
}

function Get-Application([string] $Name, [string] $ErrorText) {
    $command = Get-Command $Name -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $command) { throw $ErrorText }
    $command.Source
}

function Assert-BuildTools {
    $node = Get-Application 'node.exe' 'Node.js was not found. Install Node.js 22 LTS and reopen the launcher.'
    $version = & $node --version
    if ($LASTEXITCODE -ne 0 -or $version -notmatch '^v(\d+)\.') { throw 'Node.js is installed but could not report a usable version.' }
    if ([int]$Matches[1] -lt 22) { throw "Node.js 22 or newer is required; found $version." }
    $script:npm = Get-Application 'npm.cmd' 'npm was not found. Repair the Node.js installation with npm enabled.'
    & $script:npm --version | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'npm is installed but could not start.' }

    if ($env:USERPROFILE) {
        $cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
        if (Test-Path -LiteralPath (Join-Path $cargoBin 'cargo.exe')) { $env:Path = "$cargoBin;$env:Path" }
    }
    $rust = Get-Application 'rustc.exe' 'Rust was not found. Install Rust from rustup.rs with the MSVC toolchain.'
    $cargo = Get-Application 'cargo.exe' 'Cargo was not found. Install or repair the Rust MSVC toolchain with rustup.'
    $rustInfo = & $rust -vV
    if ($LASTEXITCODE -ne 0) { throw 'rustc exists but the Rust toolchain is not installed or configured.' }
    $hostLine = $rustInfo | Where-Object { $_ -like 'host:*' } | Select-Object -First 1
    if ($hostLine -notmatch '^host: x86_64-pc-windows-msvc$') { throw 'Select the x86_64-pc-windows-msvc Rust toolchain. This launcher targets 64-bit Windows.' }
    $releaseLine = $rustInfo | Where-Object { $_ -like 'release:*' } | Select-Object -First 1
    if ($releaseLine -notmatch '^release: (\d+\.\d+\.\d+)' -or [version]$Matches[1] -lt [version]'1.88.0') { throw 'Rust 1.88 or newer is required; update the stable MSVC toolchain.' }
    & $cargo --version | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Cargo is installed but could not start.' }

    $probeDir = Join-Path $launcherData ('msvc-' + [Guid]::NewGuid().ToString('N'))
    [void][IO.Directory]::CreateDirectory($probeDir)
    try {
        $file = Join-Path $probeDir 'probe.rs'
        [IO.File]::WriteAllText($file, 'fn main() {}')
        & $rust $file --crate-name unki_link_probe --out-dir $probeDir
        if ($LASTEXITCODE -ne 0) {
            throw 'Rust could not link a Windows executable. Install Visual Studio Build Tools, the Desktop development with C++ workload, and the Windows 10 or 11 SDK. See the linker error above.'
        }
    } finally {
        Remove-Item -LiteralPath $probeDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}

function Find-RunningApp([string] $Path) {
    foreach ($process in @(Get-Process -Name 'UnkiMediaDownloader' -ErrorAction SilentlyContinue)) {
        try { if ($process.Path -eq $Path -and -not $process.HasExited) { return $process } } catch { continue }
    }
}

function Focus-RunningApp($Process) {
    $Process.Refresh()
    if ($Process.MainWindowHandle -eq [IntPtr]::Zero) { throw 'The app process is running but its desktop window is unavailable. Close that process and retry.' }
    Add-Type -Name DesktopWindow -Namespace UnkiLauncher -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("user32.dll")]
public static extern bool IsIconic(System.IntPtr window);
[System.Runtime.InteropServices.DllImport("user32.dll")]
public static extern bool ShowWindowAsync(System.IntPtr window, int command);
[System.Runtime.InteropServices.DllImport("user32.dll")]
public static extern bool SetForegroundWindow(System.IntPtr window);
'@
    $window = $Process.MainWindowHandle
    if ([UnkiLauncher.DesktopWindow]::IsIconic($window)) { [void][UnkiLauncher.DesktopWindow]::ShowWindowAsync($window, 9) }
    [void][UnkiLauncher.DesktopWindow]::SetForegroundWindow($window)
}

try {
    if ([string]::IsNullOrWhiteSpace($Mode)) { $Mode = '' }
    if ($Mode -in @('help', '/?', '-h', '--help')) {
        Write-Host 'Usage: UnkiMediaDownloader.bat [rebuild | dev | help]'
        Write-Host 'Run without an option to launch the Windows desktop app. A fresh build is reused.'
        Write-Host 'rebuild forces a new build. dev starts Tauri with live reload.'
        exit 0
    }
    if ($Mode -notin @('', 'rebuild', 'dev')) { throw 'Unknown option. Run UnkiMediaDownloader.bat help for usage.' }
    Set-Location -LiteralPath $root
    $mutex = [Threading.Mutex]::new($false, ('Local\UnkiMediaDownloader-' + (Get-StringHash $root.ToUpperInvariant())))
    try { $locked = $mutex.WaitOne(0) } catch [Threading.AbandonedMutexException] { $locked = $true }
    if (-not $locked) { throw 'Another launcher is preparing the desktop app. Use the first launcher window.' }

    $running = Find-RunningApp $appPath
    if ($running) {
        if ($Mode) { throw 'Close the running desktop app before rebuilding or starting developer mode.' }
        Focus-RunningApp $running
        Write-Host 'The desktop app is already open.'
        exit 0
    }
    Assert-WebView
    [void][IO.Directory]::CreateDirectory($launcherData)
    $env:CARGO_TARGET_DIR = $target
    $fingerprint = Get-InputFingerprint
    $valid = $false
    if ($Mode -eq '' -and (Test-Path -LiteralPath $appPath -PathType Leaf) -and (Test-Path -LiteralPath $stamp -PathType Leaf)) {
        try {
            $previous = Get-Content -LiteralPath $stamp -Raw | ConvertFrom-Json
            $valid = $previous.inputs -eq $fingerprint -and $previous.executable -eq (Get-FileHash -LiteralPath $appPath -Algorithm SHA256).Hash
        } catch { $valid = $false }
    }
    if (-not $valid) {
        Assert-BuildTools
        $env:CARGO_NET_RETRY = '3'
        Write-Host 'Installing the locked JavaScript dependencies...'
        & $npm ci --no-audit --no-fund
        if ($LASTEXITCODE -ne 0) { throw 'npm ci failed. Check the dependency, disk, or network error above.' }
        if ($Mode -eq 'dev') {
            & $npm run tauri -- dev
            if ($LASTEXITCODE -ne 0) { throw 'Tauri developer mode failed. See the error above.' }
            exit 0
        }
        if (Test-Path -LiteralPath $stamp) { Remove-Item -LiteralPath $stamp -Force }
        Write-Host 'Building the desktop app without an installer...'
        & $npm run tauri -- build --no-bundle -- --locked
        if ($LASTEXITCODE -ne 0) { throw 'Tauri compilation failed. See the build error above.' }
        if (-not (Test-Path -LiteralPath $appPath -PathType Leaf)) { throw 'Compilation did not produce the expected executable. Check Cargo target configuration.' }
        if ((Get-InputFingerprint) -ne $fingerprint) { throw 'Build inputs changed during compilation. Run the launcher again.' }
        $manifest = @{ inputs = $fingerprint; executable = (Get-FileHash -LiteralPath $appPath -Algorithm SHA256).Hash } | ConvertTo-Json -Compress
        [IO.File]::WriteAllText($stamp, $manifest)
    }

    $handshake = Join-Path $launcherData ('startup-' + [Guid]::NewGuid().ToString('N'))
    [void][IO.Directory]::CreateDirectory($handshake)
    $env:UNKI_STARTUP_DIR = $handshake
    try { $appProcess = Start-Process -FilePath $appPath -WorkingDirectory $root -PassThru }
    finally { Remove-Item Env:UNKI_STARTUP_DIR -ErrorAction SilentlyContinue }
    $deadline = [DateTime]::UtcNow.AddSeconds(45)
    while ([DateTime]::UtcNow -lt $deadline) {
        if (Test-Path -LiteralPath (Join-Path $handshake 'failed')) { throw 'Tauri or the desktop UI failed to initialize. Check WebView2 and try rebuild.' }
        if ($appProcess.HasExited) { throw "Desktop app exited before its UI became ready (exit code $($appProcess.ExitCode)). Close any other copy or developer instance, check WebView2, and retry." }
        if ((Get-Content -LiteralPath (Join-Path $handshake 'ready') -ErrorAction SilentlyContinue) -eq [string]$appProcess.Id) {
            Write-Host 'The desktop interface is ready.'
            exit 0
        }
        Start-Sleep -Milliseconds 150
    }
    throw "The desktop interface did not report readiness within 45 seconds (process $($appProcess.Id)). Close it if it is still open, check WebView2 and try rebuild."
} catch {
    [Console]::Error.WriteLine($_.Exception.Message)
    exit 1
} finally {
    if ($handshake) { Remove-Item -LiteralPath $handshake -Recurse -Force -ErrorAction SilentlyContinue }
    if ($locked) { $mutex.ReleaseMutex() }
    if ($mutex) { $mutex.Dispose() }
}
