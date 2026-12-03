<#
.SYNOPSIS
Builds dist/YTDugem-windows-x86_64-setup.exe from dist/YTDugem-windows-x86_64.zip.

Run scripts/package-windows.py first. Needs Inno Setup 6 or later (ISCC.exe on PATH, in its
default folder, or given with -Iscc). -Test installs the result silently into a temporary folder, checks
the files, runs a headless playback check, starts the app, and uninstalls it again. -NoGui skips starting
the window, for machines without OpenGL such as GitHub's Windows runners.
#>
param(
    [string]$Iscc,
    [switch]$Test,
    [switch]$NoGui
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$zip = Join-Path $root 'dist\YTDugem-windows-x86_64.zip'
if (-not (Test-Path $zip)) { throw "Missing $zip; run scripts/package-windows.py first" }

if (-not $Iscc) {
    $found = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    $installed = "${env:ProgramFiles(x86)}", $env:ProgramFiles, "$env:LOCALAPPDATA\Programs" |
        Where-Object { $_ } |
        ForEach-Object { Get-ChildItem -Path (Join-Path $_ 'Inno Setup *\ISCC.exe') -ErrorAction SilentlyContinue } |
        Sort-Object FullName -Descending | Select-Object -ExpandProperty FullName
    $candidates = @($(if ($found) { $found.Source })) + @($installed) | Where-Object { $_ }
    if (-not $candidates) { throw 'Inno Setup not found; install it or pass -Iscc' }
    $Iscc = @($candidates)[0]
}

$metadata = cargo metadata --no-deps --format-version 1 --manifest-path (Join-Path $root 'Cargo.toml') | ConvertFrom-Json
$version = ($metadata.packages | Where-Object name -eq 'ytdugem').version

$staging = Join-Path $root 'target\installer'
if (Test-Path $staging) { Remove-Item -Recurse -Force $staging }
New-Item -ItemType Directory -Force $staging | Out-Null
& "$env:SystemRoot\System32\tar.exe" -xf $zip -C $staging
if ($LASTEXITCODE) { throw "Could not extract $zip" }
$source = Join-Path $staging 'YTDugem'

& $Iscc /Q "/DAppVersion=$version" "/DSourceDir=$source" "/DOutputDir=$(Join-Path $root 'dist')" (Join-Path $root 'packaging\windows\ytdugem.iss')
if ($LASTEXITCODE) { throw "ISCC failed with $LASTEXITCODE" }
$setup = Join-Path $root 'dist\YTDugem-windows-x86_64-setup.exe'
Write-Host "Installer: $setup"

if ($Test) {
    $dir = Join-Path $env:TEMP "ytdugem-installer-test-$PID"
    $data = Join-Path $env:TEMP "ytdugem-installer-data-$PID"
    $log = Join-Path $env:TEMP "ytdugem-installer-$PID.log"
    $savedEnv = @{
        BITCHORD_DATA_DIR = $env:BITCHORD_DATA_DIR
        BITCHORD_AUDIO_OUTPUT = $env:BITCHORD_AUDIO_OUTPUT
        YTDUGEM_NO_UPDATE_CHECK = $env:YTDUGEM_NO_UPDATE_CHECK
    }
    $p = Start-Process $setup -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "`"/DIR=$dir`"", "`"/LOG=$log`"" -Wait -PassThru
    if ($p.ExitCode) { throw "Setup exited with $($p.ExitCode); see $log" }
    try {
        foreach ($file in 'YTDugem.exe', 'unins000.exe') {
            if (-not (Test-Path (Join-Path $dir $file))) { throw "Installed copy is missing $file" }
        }
        if (Test-Path (Join-Path $dir 'tools')) { throw 'The installer carries a tools folder' }
        $env:BITCHORD_DATA_DIR = $data
        $env:BITCHORD_AUDIO_OUTPUT = 'null'
        $env:YTDUGEM_NO_UPDATE_CHECK = '1'
        New-Item -ItemType Directory -Force $data | Out-Null
        # Five seconds of silent 8 kHz mono 16-bit PCM; the check needs time to pause, seek and resume.
        $wav = Join-Path $data 'silence.wav'
        $header = [byte[]](82,73,70,70,164,56,1,0,87,65,86,69,102,109,116,32,16,0,0,0,1,0,1,0,64,31,0,0,128,62,0,0,2,0,16,0,100,97,116,97,128,56,1,0)
        [IO.File]::WriteAllBytes($wav, $header + [byte[]]::new(80000))
        $report = Join-Path $data 'playback.json'
        $stderr = Join-Path $data 'stderr.log'
        $check = Start-Process (Join-Path $dir 'YTDugem.exe') -ArgumentList '--check-playback', "`"$wav`"", "`"$report`"" -Wait -PassThru -RedirectStandardError $stderr
        if ($check.ExitCode -or -not (Test-Path $report) -or -not (Get-Content $report -Raw | ConvertFrom-Json).ok) {
            throw "Installed playback check failed with $($check.ExitCode): $(Get-Content $stderr -Raw)"
        }
        foreach ($file in 'tools\mpv.exe', 'tools\yt-dlp.exe', 'tools\ffmpeg.exe', 'tools\deno.exe', 'runtime-sources.json') {
            if (-not (Test-Path (Join-Path $dir $file))) { throw "The tools download left out $file" }
        }
        Write-Host 'Installed copy downloads its tools and plays audio (null output).'
        if (-not $NoGui) {
            $app = Start-Process (Join-Path $dir 'YTDugem.exe') -PassThru
            Start-Sleep -Seconds 5
            if ($app.HasExited) { throw "Installed YTDugem exited at start with $($app.ExitCode)" }
            Stop-Process $app -Force
            $app.WaitForExit()
            Write-Host 'Installed copy starts.'
        }
    } finally {
        foreach ($pair in $savedEnv.GetEnumerator()) {
            if ($null -eq $pair.Value) {
                Remove-Item "Env:$($pair.Key)" -ErrorAction SilentlyContinue
            } else {
                Set-Item "Env:$($pair.Key)" $pair.Value
            }
        }
        $uninst = Join-Path $dir 'unins000.exe'
        if (Test-Path $uninst) {
            $u = Start-Process $uninst -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART' -Wait -PassThru
            if ($u.ExitCode) { Write-Warning "Uninstaller exited with $($u.ExitCode)" }
            # The uninstaller hands off to a temporary copy; give it a moment to finish.
            for ($i = 0; $i -lt 30 -and (Test-Path (Join-Path $dir 'YTDugem.exe')); $i++) { Start-Sleep -Milliseconds 500 }
        }
        Remove-Item -Recurse -Force $data -ErrorAction SilentlyContinue
        Remove-Item -Force $log -ErrorAction SilentlyContinue
    }
    if (Test-Path (Join-Path $dir 'YTDugem.exe')) { throw "Uninstall left files in $dir" }
    foreach ($item in 'tools', 'runtime-sources.json') {
        if (Test-Path (Join-Path $dir $item)) { throw "Uninstall left $dir\$item" }
    }
    Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
    Write-Host 'Install, start and uninstall passed.'
}
