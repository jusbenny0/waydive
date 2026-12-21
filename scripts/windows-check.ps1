# First run of Waydive on Windows: goes through the checklist in
# docs/windows.md (rows 1-9) as far as a script can. It moves the real mouse
# and keyboard: run it only yourself, at the laptop, and do not touch the
# mouse while it runs (it waits for 15 s of a still mouse first).
#
#   powershell -ExecutionPolicy Bypass -File scripts\windows-check.ps1
#   options: -SkipBuild (use the existing target\release\waydive.exe)
#            -SkipTimeout (skip the 60 s confirmation timeout check)
#
# Results: C:\waydive-vysledky\<time>\ (summary.txt, outputs, screenshots).
# It opens only its own windows (Notepad with a test file, Explorer in a
# test folder, one PowerShell window) and closes them at the end. Nothing is
# saved, nothing is sent anywhere, no administrator rights are used.
param([switch]$SkipBuild, [switch]$SkipTimeout)

# Continue: with Stop, Windows PowerShell 5.1 turns cargo's progress on
# stderr into errors. Failures are checked and thrown explicitly.
$ErrorActionPreference = 'Continue'
$Root = Split-Path -Parent $PSScriptRoot
$Exe = Join-Path $Root 'rust\target\release\waydive.exe'
$Stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$Out = "C:\waydive-vysledky\$Stamp"
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$Summary = Join-Path $Out 'summary.txt'
$Opened = New-Object System.Collections.ArrayList   # processes we started

function Result($name, $status, $note) {
    $line = "${name}: $status"
    if ($note) { $line += " - $note" }
    Add-Content -Path $Summary -Value $line -Encoding UTF8
    Write-Host $line
}

# Czech test text, written as \u escapes so the JSON sent to the server is
# plain ASCII whatever the console code page is.
$CzechJson = 'P\u0159\u00edli\u0161 \u017elu\u0165ou\u010dk\u00fd k\u016f\u0148 \u00fap\u011bl \u010f\u00e1belsk\u00e9 \u00f3dy'
$CzechText = [regex]::Unescape($CzechJson)

# ---------------------------------------------------------------- MCP client
# One waydive server per check, JSON-RPC over stdin/stdout like Claude Code.
function Start-Mcp([switch]$Dry) {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $Exe
    $psi.Arguments = 'mcp'
    $psi.UseShellExecute = $false
    $psi.RedirectStandardInput = $true
    $psi.RedirectStandardOutput = $true
    $psi.StandardOutputEncoding = [System.Text.Encoding]::UTF8
    if ($Dry) { $psi.EnvironmentVariables['WAYDIVE_DRY_RUN'] = '1' }
    $p = [System.Diagnostics.Process]::Start($psi)
    $script:McpId = 0
    Send-Mcp $p 'initialize' '{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"windows-check","version":"1"}}' | Out-Null
    $p.StandardInput.WriteLine('{"jsonrpc":"2.0","method":"notifications/initialized"}')
    $p.StandardInput.Flush()
    return $p
}

function Send-Mcp($p, $method, $paramsJson) {
    $script:McpId++
    $id = $script:McpId
    $p.StandardInput.WriteLine('{"jsonrpc":"2.0","id":' + $id + ',"method":"' + $method + '","params":' + $paramsJson + '}')
    $p.StandardInput.Flush()
    while ($true) {
        $line = $p.StandardOutput.ReadLine()
        if ($null -eq $line) { throw "waydive mcp ended (call $method)" }
        $o = $line | ConvertFrom-Json
        if ($o.id -eq $id) { return $o }
    }
}

$script:Shot = 0
# Call a tool, append "--- name args (ms)" and its text to $Out\$tag.txt,
# save images as $Out\$tag-N.png; returns the text.
function Tool($p, $tag, $name, $argsJson) {
    if (-not $argsJson) { $argsJson = '{}' }
    $t = [System.Diagnostics.Stopwatch]::StartNew()
    $r = Send-Mcp $p 'tools/call' ('{"name":"' + $name + '","arguments":' + $argsJson + '}')
    $ms = $t.ElapsedMilliseconds
    $text = ''
    if ($r.error) { $text = "JSON-RPC error: " + $r.error.message }
    foreach ($c in $r.result.content) {
        if ($c.type -eq 'text') { $text += $c.text + "`n" }
        elseif ($c.type -eq 'image') {
            $script:Shot++
            $png = Join-Path $Out ("$tag-" + $script:Shot + '.png')
            [System.IO.File]::WriteAllBytes($png, [Convert]::FromBase64String($c.data))
            $text += "[image saved to $png]`n"
        }
    }
    Add-Content -Path (Join-Path $Out "$tag.txt") -Value "--- $name $argsJson (${ms} ms)`n$text" -Encoding UTF8
    return $text
}

function Stop-Mcp($p) {
    try { $p.StandardInput.Close() } catch {}
    if (-not $p.WaitForExit(5000)) { $p.Kill() }
}

# ------------------------------------------------------------- own windows
function Start-Own($file, $argList) {
    if ($argList) { $proc = Start-Process -FilePath $file -ArgumentList $argList -PassThru }
    else { $proc = Start-Process -FilePath $file -PassThru }
    [void]$Opened.Add($proc)
    Start-Sleep -Seconds 2
    return $proc
}

$TestDir = Join-Path $Out 'explorer-test'
New-Item -ItemType Directory -Force -Path $TestDir | Out-Null
'a' | Set-Content (Join-Path $TestDir 'dokument.txt')
'b' | Set-Content (Join-Path $TestDir 'poznamky.txt')
New-Item -ItemType Directory -Force -Path (Join-Path $TestDir 'projekty') | Out-Null
$NoteFile = Join-Path $Out 'notepad-test.txt'
'' | Set-Content $NoteFile

function Open-Explorer {
    Start-Process -FilePath explorer.exe -ArgumentList "`"$TestDir`""
    Start-Sleep -Seconds 3
}
function Close-Explorer {
    try {
        (New-Object -ComObject Shell.Application).Windows() |
            Where-Object { $_.LocationURL -like '*explorer-test*' } |
            ForEach-Object { $_.Quit() }
    } catch {}
}
function Open-Notepad { return (Start-Own 'notepad.exe' "`"$NoteFile`"") }
function Close-Own {
    foreach ($p in $Opened) { try { if (-not $p.HasExited) { $p.Kill() } } catch {} }
    # Windows 11 Notepad may run under another process id than the one started
    Get-Process notepad -ErrorAction SilentlyContinue |
        Where-Object { $_.MainWindowTitle -like '*notepad-test*' } |
        ForEach-Object { try { $_.Kill() } catch {} }
    Close-Explorer
}

# ------------------------------------------------------------------- start
Write-Host "Waydive check on Windows. Results: $Out"
Write-Host "It moves the mouse and types into its own Notepad, Explorer and PowerShell windows."
$ok = Read-Host "Type ano to start"
if ($ok -ne 'ano') { Write-Host 'Stopped.'; exit 2 }

Add-Type -AssemblyName System.Windows.Forms
Write-Host 'Waiting for 15 s without mouse movement (do not touch the mouse) ...'
$still = 0
$last = [System.Windows.Forms.Cursor]::Position
while ($still -lt 15) {
    Start-Sleep -Seconds 1
    $now = [System.Windows.Forms.Cursor]::Position
    if ($now -eq $last) { $still++ } else { $still = 0; $last = $now }
}

$ver = [System.Environment]::OSVersion.Version
$dpi = (Get-ItemProperty 'HKCU:\Control Panel\Desktop\WindowMetrics' -ErrorAction SilentlyContinue).AppliedDPI
$commit = (git -C $Root log -1 --format='%h %s' 2>$null)
Add-Content -Path $Summary -Value "windows $ver, display $dpi dpi ($([int]($dpi / 96 * 100)) %), commit $commit" -Encoding UTF8

try {
    # 1 build
    if ($SkipBuild) { Result '1 build' 'SKIP' 'existing waydive.exe' }
    else {
        Push-Location (Join-Path $Root 'rust')
        $t = [System.Diagnostics.Stopwatch]::StartNew()
        & cargo build --release *> (Join-Path $Out 'build.txt')
        $code = $LASTEXITCODE
        Pop-Location
        if ($code -eq 0) { Result '1 build' 'OK' ("{0:N0} s" -f $t.Elapsed.TotalSeconds) }
        else { Result '1 build' 'FAIL' 'see build.txt'; throw 'build failed' }
    }
    if (-not (Test-Path $Exe)) { Result '1 build' 'FAIL' "no $Exe"; throw 'no exe' }

    # 2 apps
    & $Exe apps *> (Join-Path $Out 'apps.txt')
    & $Exe apps notepad *>> (Join-Path $Out 'apps.txt')
    $apps = Get-Content (Join-Path $Out 'apps.txt') -Raw
    if ($apps -match 'notepad') { Result '2 apps' 'OK' 'see apps.txt (check the user folders)' }
    else { Result '2 apps' 'FAIL' 'notepad not listed, see apps.txt' }

    # 3 observe in Explorer and Notepad, dry run (nothing is changed)
    Open-Explorer
    $m = Start-Mcp -Dry
    $e = Tool $m 'observe-explorer' 'observe' '{}'
    Tool $m 'observe-explorer' 'screenshot' '{}' | Out-Null
    Stop-Mcp $m
    Close-Explorer
    $np = Open-Notepad
    $m = Start-Mcp -Dry
    $n = Tool $m 'observe-notepad' 'observe' '{}'
    Tool $m 'observe-notepad' 'screenshot' '{}' | Out-Null
    Stop-Mcp $m
    $eOk = $e -match 'dokument' -and $e -match 'projekty'
    $nOk = ($n -split "`n" | Where-Object { $_ -match '^\s*\[\d+\]' }).Count -ge 3
    if ($eOk -and $nOk) { Result '3 observe' 'OK' 'compare observe-*.txt coordinates with observe-*.png; times in ms per call' }
    else { Result '3 observe' 'FAIL' "explorer files listed: $eOk, notepad elements >= 3: $nOk (see observe-*.txt)" }

    # 4 click the text area and type Czech text in Notepad (live)
    $m = Start-Mcp
    Tool $m 'notepad-type' 'focus_window' '{"pattern":"notepad-test","by":"name"}' | Out-Null
    $o = Tool $m 'notepad-type' 'observe' '{}'
    $area = [regex]::Match($o, '\[(\d+)\] (document|edit|text)[^\n]*')
    if ($area.Success) { Tool $m 'notepad-type' 'click' ('{"element":' + $area.Groups[1].Value + '}') | Out-Null }
    Tool $m 'notepad-type' 'type_text' ('{"text":"' + $CzechJson + '"}') | Out-Null
    Start-Sleep -Milliseconds 500
    $after = Tool $m 'notepad-type' 'observe' '{}'
    Tool $m 'notepad-type' 'screenshot' '{}' | Out-Null
    Stop-Mcp $m
    if ($after.Contains($CzechText)) { Result '4 type Czech' 'OK' 'the text area shows the text exactly' }
    else { Result '4 type Czech' 'CHECK' 'text not found in the tree; look at notepad-type-*.png' }

    # 5 right click in Explorer -> context menu listed first
    Open-Explorer
    $m = Start-Mcp
    $o = Tool $m 'popup' 'observe' '{}'
    $item = [regex]::Match($o, "\[(\d+)\] list item 'dokument")
    if ($item.Success) {
        Tool $m 'popup' 'click' ('{"element":' + $item.Groups[1].Value + ',"button":"right"}') | Out-Null
        Start-Sleep -Milliseconds 700
        $p1 = Tool $m 'popup' 'observe' '{}'
        Tool $m 'popup' 'screenshot' '{}' | Out-Null
        Tool $m 'popup' 'press_key' '{"combo":"escape"}' | Out-Null
        if ($p1 -match 'popup open:') { Result '5 context menu' 'OK' 'listed first, see popup.txt' }
        else { Result '5 context menu' 'MISSING' 'no popup header; see popup.txt and popup-*.png' }
    } else { Result '5 context menu' 'FAIL' 'file dokument.txt not found in Explorer, see popup.txt' }
    Stop-Mcp $m

    # 6 focus_window: Notepad back to the front
    $m = Start-Mcp
    $f = Tool $m 'focus' 'focus_window' '{"pattern":"notepad-test","by":"name"}'
    Start-Sleep -Milliseconds 500
    $w = Tool $m 'focus' 'list_apps' '{"query":"notepad"}'
    Stop-Mcp $m
    if ($f -match '(?i)error|refused|not found') { Result '6 focus_window' 'FAIL' 'see focus.txt' }
    else { Result '6 focus_window' 'DONE' 'see focus.txt: the active window should be notepad-test' }
    Close-Explorer

    # 7 typing into PowerShell must ask; No and the timeout both refuse
    $ps = Start-Own 'powershell.exe' '-NoExit -Command Write-Host waydive-confirm-test'
    Write-Host ''
    Write-Host '>>> A Waydive confirmation box will open: click NO (Ne). <<<'
    $m = Start-Mcp
    Tool $m 'confirm' 'focus_window' '{"pattern":"PowerShell","by":"name"}' | Out-Null
    $c = Tool $m 'confirm' 'type_text' '{"text":"echo waydive-confirm-test"}'
    Stop-Mcp $m
    if ($c -match '(?i)not done|denied') { Result '7a confirm, No' 'OK' 'refused (check the PowerShell window shows nothing typed)' }
    else { Result '7a confirm, No' 'FAIL' 'see confirm.txt' }
    if ($SkipTimeout) { Result '7b confirm, timeout' 'SKIP' '' }
    else {
        Write-Host '>>> The box opens again: do NOT click, wait 60 s. <<<'
        $m = Start-Mcp
        Tool $m 'confirm-timeout' 'focus_window' '{"pattern":"PowerShell","by":"name"}' | Out-Null
        $c = Tool $m 'confirm-timeout' 'type_text' '{"text":"echo waydive-confirm-test"}'
        Stop-Mcp $m
        if ($c -match '(?i)not done|denied') { Result '7b confirm, timeout' 'OK' 'refused after the timeout' }
        else { Result '7b confirm, timeout' 'FAIL' 'see confirm-timeout.txt' }
    }
    try { $ps.Kill() } catch {}

    # 8 screenshot + click_in_screenshot (centre of the Notepad window)
    $m = Start-Mcp
    Tool $m 'shot-click' 'focus_window' '{"pattern":"notepad-test","by":"name"}' | Out-Null
    Tool $m 'shot-click' 'screenshot' '{}' | Out-Null
    $png = Get-ChildItem $Out -Filter 'shot-click-*.png' | Select-Object -Last 1
    if ($png) {
        Add-Type -AssemblyName System.Drawing
        $img = [System.Drawing.Image]::FromFile($png.FullName)
        $cx = [int]($img.Width / 2); $cy = [int]($img.Height / 2)
        $img.Dispose()
        $r = Tool $m 'shot-click' 'click_in_screenshot' ('{"x":' + $cx + ',"y":' + $cy + '}')
        Result '8 click_in_screenshot' 'DONE' "image centre ($cx,$cy) -> see shot-click.txt for the screen point; it must be the middle of the Notepad window"
    } else { Result '8 click_in_screenshot' 'FAIL' 'no screenshot, see shot-click.txt' }
    Stop-Mcp $m

    # 9 admin windows (UIPI): needs a window started as administrator
    Result '9 admin app' 'MANUAL' 'start e.g. Notepad as administrator and ask Claude to type into it: it must fail visibly'
}
catch {
    Result 'stopped' 'ERROR' $_.Exception.Message
}
finally {
    Close-Own
    Write-Host ''
    Get-Content $Summary
    Write-Host "Results: $Out"
}
