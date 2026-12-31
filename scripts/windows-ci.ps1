param([Parameter(Mandatory)][ValidateSet("x64","arm64")][string]$Arch)
$ErrorActionPreference = "Stop"
$PSNativeCommandUseErrorActionPreference = $true
$target = if ($Arch -eq 'arm64') {'aarch64-pc-windows-msvc'} else {'x86_64-pc-windows-msvc'}
if ([System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString() -ne $Arch) { throw "Wrong runner architecture" }
if (!(Get-Command rustup -ErrorAction SilentlyContinue)) {
    Invoke-WebRequest "https://static.rust-lang.org/rustup/dist/$target/rustup-init.exe" -OutFile "$env:RUNNER_TEMP/rustup-init.exe"
    & "$env:RUNNER_TEMP/rustup-init.exe" -y --profile minimal --default-host $target
    $env:Path = "$HOME\.cargo\bin;$env:Path"
}
rustup toolchain install "stable-$target" --profile minimal --no-self-update
$env:RUSTUP_TOOLCHAIN = "stable-$target"
rustc -vV
npm ci --no-audit --no-fund
node --test (Get-ChildItem src/*.test.js).FullName
npm run tauri -- build --bundles nsis -- --locked
$release = 'src-tauri/target/release'
$setup = @(Get-ChildItem "$release/bundle/nsis/*-setup.exe")
if ($setup.Count -ne 1) { throw "Expected one NSIS installer" }
$version = (Get-Content package.json -Raw | ConvertFrom-Json).version
$dir = Join-Path $env:RUNNER_TEMP "Puerto-$Arch"
function Invoke-PuertoInstaller([string]$Filename,[string[]]$Parameters) {
    $proc = Start-Process -FilePath $Filename -ArgumentList $Parameters -PassThru
    if (!$proc.WaitForExit(180000) -or $proc.ExitCode -ne 0) { throw "Installer failed: $Filename" }
}
function Test-PuertoInstaller {
    Invoke-PuertoInstaller $setup[0].FullName @('/S',"/D=$dir")
    $exe = Join-Path $dir "puerto.exe"
    $bytes = [IO.File]::ReadAllBytes($exe)
    $machine = [BitConverter]::ToUInt16($bytes,[BitConverter]::ToInt32($bytes,60)+4)
    $expected = if ($Arch -eq "arm64") {0xaa64} else {0x8664}
    if ($machine -ne $expected) { throw "PE architecture mismatch: $machine" }
    if ((Get-FileHash $exe).Hash -ne (Get-FileHash "$release/puerto.exe").Hash) { throw "Installer payload mismatch" }
    if (!(Test-Path "$dir/licenses/Electerm.txt")) { throw 'Missing Electerm license' }
    if (!(Test-Path "$dir/licenses/Windows.txt")) { throw 'Missing Windows license notices' }
    Write-Host "Installed Puerto $version $Arch, machine $machine"
    $app = Start-Process -FilePath $exe -PassThru
    try {
        for ($i = 0; $i -lt 60; $i++) {
            Start-Sleep -Milliseconds 500
            $app.Refresh()
            if ($app.HasExited) { throw 'Puerto closed before startup' }
            $shell = Get-CimInstance Win32_Process -Filter "ParentProcessId=$($app.Id) AND Name='powershell.exe'"
            if ($shell -and $app.MainWindowHandle -ne 0) { break }
        }
        if (!$shell -or $app.MainWindowHandle -eq 0) { throw 'No interactive PowerShell window' }
        Write-Host "Launched PowerShell on $Arch"
        if (!$app.CloseMainWindow() -or !$app.WaitForExit(15000)) { throw 'Puerto did not exit' }
        if (Get-Process -Id $shell.ProcessId -ErrorAction SilentlyContinue) { throw 'Shell still running' }
    } finally {
        if (!$app.HasExited) { $app.Kill($true) }
    }
    Invoke-PuertoInstaller "$dir/uninstall.exe" @('/S')
    # NSIS can finish the uninstall from a temporary child process.
    for ($i = 0; $i -lt 80 -and (Test-Path $exe); $i++) { Start-Sleep -Milliseconds 250 }
    if (Test-Path $exe) { throw "Uninstall failed" }
    Write-Host "Uninstalled Puerto on $Arch"
}

# Keep diagnostics from the SSH tests even if the installer smoke test fails.
try {
    Test-PuertoInstaller
} finally {
    cargo test --manifest-path src-tauri/Cargo.toml --release --features custom-protocol --locked
    cargo test --manifest-path src-tauri/Cargo.toml --release --features custom-protocol --locked keychain_round_trip -- --ignored
    python -m pip install --disable-pip-version-check asyncssh
    python tests/windows_ssh.py
}

New-Item -ItemType Directory -Force packages | Out-Null
$filename = "packages/Puerto-$version-windows-$Arch-setup.exe"
Copy-Item $setup[0].FullName $filename
Write-Host "$((Get-FileHash $filename).Hash)  $filename"
