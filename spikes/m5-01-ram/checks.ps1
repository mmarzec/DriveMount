# SPDX-License-Identifier: GPL-3.0-or-later
# Spike M5-01: the local-disk checks (OD-7), run from a normal, unelevated PowerShell.
#   powershell -ExecutionPolicy Bypass -File checks.ps1 [-Letter R]
param([string]$Letter = 'R')

$ErrorActionPreference = 'Stop'
# Native programs write warnings to stderr; that must not stop the script.
$PSNativeCommandUseErrorActionPreference = $false
$exe = Join-Path $PSScriptRoot 'target\release\m5-01-ram.exe'
$root = "${Letter}:\"
$results = New-Object System.Collections.Generic.List[object]
function Check($name, $ok, $detail) {
    $results.Add([pscustomobject]@{ Check = $name; Ok = [bool]$ok; Detail = "$detail" })
    Write-Host ("{0} {1}: {2}" -f ($(if ($ok) { 'PASS' } else { 'FAIL' })), $name, $detail)
}

function Start-Drive([string[]]$extra = @()) {
    $info = New-Object System.Diagnostics.ProcessStartInfo $exe
    $info.Arguments = (@('mount', "${Letter}:") + $extra) -join ' '
    $info.UseShellExecute = $false
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $process = [System.Diagnostics.Process]::Start($info)
    while ($true) {
        $line = $process.StandardOutput.ReadLine()
        if ($null -eq $line) { throw 'the drive did not mount' }
        Write-Host "  > $line"
        if ($line -like 'mounted*') { break }
    }
    $process
}

function Stop-Drive($process) {
    $process.StandardInput.WriteLine('quit')
    $process.StandardInput.Close()
    $rest = $process.StandardOutput.ReadToEnd()
    $process.WaitForExit()
    $rest.Trim().Split("`n") | ForEach-Object { Write-Host "  > $_" }
}

function Letter-Present { [bool]([System.IO.DriveInfo]::GetDrives() | Where-Object Name -eq $root) }

$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$admin = (New-Object Security.Principal.WindowsPrincipal $identity).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
Check 'Unelevated' (-not $admin) "IsInRole(Administrator) = $admin"
if (Letter-Present) { throw "$root is taken" }

# --- 1. Mount, and what Windows and Explorer make of it ---
$drive = Start-Drive
$info = New-Object System.IO.DriveInfo $root
Check 'Drive type' ($info.DriveType -eq 'Fixed') "$($info.DriveType), format $($info.DriveFormat), label '$($info.VolumeLabel)', size $([math]::Round($info.TotalSize / 1GB)) GiB"
$wmi = Get-CimInstance Win32_LogicalDisk -Filter "DeviceID='${Letter}:'"
Check 'WMI DriveType' ($wmi.DriveType -eq 3) "DriveType $($wmi.DriveType) (3 = local disk, 4 = network), ProviderName '$($wmi.ProviderName)'"
$shell = New-Object -ComObject Shell.Application
$item = $shell.NameSpace(17).Items() | Where-Object { $_.Path -eq $root }
Check 'Shell "This PC"' ($null -ne $item) "name '$($item.Name)', type '$($item.Type)'"
$netUse = (net use 2>&1 | Out-String)
Check 'Not in net use' ($netUse -notmatch "${Letter}:") 'net use does not list it'

# --- 2. Recycle Bin: SHFileOperation with FOF_ALLOWUNDO, as Explorer's Delete ---
Add-Type -Namespace Spike -Name Shell -MemberDefinition @'
[System.Runtime.InteropServices.StructLayout(System.Runtime.InteropServices.LayoutKind.Sequential, CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
public struct SHFILEOPSTRUCT {
    public System.IntPtr hwnd; public uint wFunc; public string pFrom; public string pTo;
    public ushort fFlags; public bool fAnyOperationsAborted; public System.IntPtr hNameMappings; public string lpszProgressTitle;
}
[System.Runtime.InteropServices.DllImport("shell32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
public static extern int SHFileOperation(ref SHFILEOPSTRUCT op);
public static int Recycle(string path) {
    var op = new SHFILEOPSTRUCT();
    op.wFunc = 3; // FO_DELETE
    op.pFrom = path + "\0\0";
    op.fFlags = 0x40 | 0x10 | 0x400 | 0x4; // ALLOWUNDO | NOCONFIRMATION | NOERRORUI | SILENT
    return SHFileOperation(ref op);
}
'@
Set-Content -Path "${root}recycle-me.txt" -Value 'spike'
$code = [Spike.Shell]::Recycle("${root}recycle-me.txt")
$bin = Test-Path -LiteralPath "${root}`$RECYCLE.BIN"
$inBin = @($shell.NameSpace(10).Items() | Where-Object { $_.Name -like 'recycle-me*' }).Count
Check 'Recycle Bin' ($code -eq 0 -and -not (Test-Path "${root}recycle-me.txt")) "SHFileOperation = $code; `$RECYCLE.BIN on the drive: $bin; items in the Recycle Bin named recycle-me: $inBin"

# --- 3. TEMP on the drive: a build and two installers ---
New-Item -ItemType Directory "${root}tmp" | Out-Null
$saved = @{ TEMP = $env:TEMP; TMP = $env:TMP }
$env:TEMP = "${root}tmp"; $env:TMP = "${root}tmp"
try {
    # A Rust build with one dependency (from the local registry cache), target dir on the drive too.
    New-Item -ItemType Directory "${root}build\src" | Out-Null
    Set-Content "${root}build\Cargo.toml" "[package]`nname = `"ramtest`"`nversion = `"0.1.0`"`nedition = `"2021`"`n[dependencies]`nfastrand = `"2`"`n[workspace]"
    Set-Content "${root}build\src\main.rs" 'fn main() { println!("{}", fastrand::u32(..) % 1 + 42); }'
    $started = Get-Date
    Push-Location "${root}build"
    $ErrorActionPreference = 'Continue'
    $build = (cargo build --release --offline 2>&1 | Out-String)
    $ErrorActionPreference = 'Stop'
    $ok = $LASTEXITCODE -eq 0
    $out = if ($ok) { (& "${root}build\target\release\ramtest.exe") } else { '' }
    Pop-Location
    $warn = ($build -split "`n" | Where-Object { $_ -match 'warn' } | ForEach-Object { $_.Trim() }) -join ' / '
    Check 'cargo build with TEMP and target on the drive' ($ok -and $out -eq '42') ("{0:N1} s, ran: '{1}'; warnings: {2}" -f ((Get-Date) - $started).TotalSeconds, $out, $warn)
    if (-not $ok) { Write-Host $build }

    # MSI: an administrative install (extracts, installs nothing), with its log on the drive.
    $msi = Get-ChildItem (Join-Path $PSScriptRoot '..\..\target\package*\*.msi') | Sort-Object LastWriteTime | Select-Object -Last 1
    if ($msi) {
        $p = Start-Process msiexec -ArgumentList '/a', "`"$($msi.FullName)`"", '/qn', "TARGETDIR=${root}msi-admin", '/l*v', "${root}tmp\msi.log" -Wait -PassThru
        $files = @(Get-ChildItem "${root}msi-admin" -Recurse -File -ErrorAction SilentlyContinue).Count
        Check 'msiexec /a with TEMP on the drive' ($p.ExitCode -eq 0 -and $files -gt 0) "$($msi.Name): exit $($p.ExitCode), $files files"
    }
    # A WiX bundle (setup.exe): /layout copies its engine to %TEMP% first, then the payloads.
    $setup = Get-ChildItem (Join-Path $PSScriptRoot '..\..\target\package*\*setup.exe') | Sort-Object LastWriteTime | Select-Object -Last 1
    if ($setup) {
        $p = Start-Process $setup.FullName -ArgumentList '/layout', "${root}layout", '/quiet', '/log', "${root}tmp\setup.log" -Wait -PassThru
        $files = @(Get-ChildItem "${root}layout" -Recurse -File -ErrorAction SilentlyContinue).Count
        $temp = @(Get-ChildItem "${root}tmp" -Recurse -Force -ErrorAction SilentlyContinue).Count
        Check 'setup.exe /layout with TEMP on the drive' ($p.ExitCode -eq 0 -and $files -gt 0) "$($setup.Name): exit $($p.ExitCode), $files files laid out, $temp entries under ${root}tmp"
    }
} finally {
    $env:TEMP = $saved.TEMP; $env:TMP = $saved.TMP
}

# --- 3b. Programs that ask for a file's final path (GetFinalPathNameByHandle) ---
$ErrorActionPreference = 'Continue'
New-Item -ItemType Directory "${root}tools" -ErrorAction SilentlyContinue | Out-Null
Set-Content "${root}tools\a.txt" 'a'
$r = (& $exe final-path "${root}tools" 2>&1 | Select-Object -Last 1) -replace '\s+', ' '
Check 'Rust std::fs::canonicalize' ($r -match 'Ok\(') $r
if (Get-Command git -ErrorAction SilentlyContinue) {
    Push-Location "${root}tools"
    $g = & {
        git init -q 2>&1
        git add a.txt 2>&1
        git -c user.name=s -c user.email=s@s commit -qm a 2>&1
        git status --short 2>&1
        git rev-parse --show-toplevel 2>&1
    } | Out-String
    $gitOk = $LASTEXITCODE -eq 0 -and $g -notmatch 'fatal|error'
    Pop-Location
    Check 'git init, commit, status, rev-parse' $gitOk (($g -split "`n" | Where-Object { $_.Trim() }) -join ' / ')
}
# strict=True needs Python 3.10 or later; without it, realpath falls back to the path as given.
$python = (Get-Command python3.14, python -ErrorAction SilentlyContinue | Select-Object -First 1).Source
$python314 = "$env:LOCALAPPDATA\Programs\Python\Python314\python.exe"
if (Test-Path $python314) { $python = $python314 }
if ($python) {
    $py = (& $python -c "import os,sys; print(os.path.realpath(sys.argv[1]), os.path.realpath(sys.argv[1], strict=True))" "${root}tools\a.txt" 2>&1 | Out-String).Trim()
    Check 'Python os.path.realpath(strict=True)' ($LASTEXITCODE -eq 0) ($py -split "`n" | Select-Object -Last 1)
}
if (Get-Command node -ErrorAction SilentlyContinue) {
    $nd = (node -e "console.log(require('fs').realpathSync.native(process.argv[1]))" "${root}tools\a.txt" 2>&1 | Out-String).Trim()
    Check 'Node fs.realpathSync.native' ($LASTEXITCODE -eq 0) ($nd -split "`n" | Select-Object -First 1)
}
$ErrorActionPreference = 'Stop'

# --- 4. Clean unmount ---
Stop-Drive $drive
Check 'Unmount removes the letter' (-not (Letter-Present)) ''

# --- 5. Kill with a file open (NFR-REL-04) ---
$drive = Start-Drive
$stream = [System.IO.File]::Open("${root}open.txt", 'Create', 'ReadWrite', 'None')
$stream.Write([byte[]](1, 2, 3), 0, 3)
$started = Get-Date
Stop-Process -Id $drive.Id -Force
$gone = $false
for ($i = 0; $i -lt 50; $i++) {
    if (-not (Letter-Present)) { $gone = $true; break }
    Start-Sleep -Milliseconds 100
}
$took = ((Get-Date) - $started).TotalMilliseconds
try { $stream.Dispose() } catch { }
Check 'Kill removes the letter' $gone ("within {0:N0} ms" -f $took)

# --- 6. Mount and unmount timings ---
$times = @()
for ($i = 0; $i -lt 10; $i++) {
    $started = Get-Date
    $d = Start-Drive
    Stop-Drive $d
    $times += ((Get-Date) - $started).TotalMilliseconds
}
Check 'Mount + unmount x10' (-not (Letter-Present)) ("median {0:N0} ms per cycle (process start included)" -f ($times | Sort-Object)[5])

Write-Host ''
$results | Format-Table -AutoSize -Wrap
