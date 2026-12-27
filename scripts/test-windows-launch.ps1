# Launch the packaged Windows app the way a player does, and check what they would see.
param([Parameter(Mandatory)][string]$Exe)
$ErrorActionPreference = "Stop"
$Exe = (Resolve-Path $Exe).Path
$Temp = Join-Path ([System.IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
New-Item -ItemType Directory -Path $Temp | Out-Null
$Started = @()

function Check([bool]$Passed, [string]$What) {
    if (-not $Passed) { throw "FAILED: $What" }
    Write-Host "ok - $What"
}

function Wait-Until([scriptblock]$Condition, [int]$Seconds = 20) {
    $Deadline = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $Deadline) {
        if (& $Condition) { return $true }
        Start-Sleep -Milliseconds 250
    }
    return $false
}

function Get-FreePort {
    $Listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)
    $Listener.Start()
    $Port = $Listener.LocalEndpoint.Port
    $Listener.Stop()
    return $Port
}

function Start-App([string]$Name, [string[]]$Arguments = @()) {
    $Options = @{
        FilePath = $Exe
        PassThru = $true
        RedirectStandardOutput = Join-Path $Temp "$Name.out"
        RedirectStandardError = Join-Path $Temp "$Name.err"
    }
    if ($Arguments.Count) { $Options.ArgumentList = $Arguments }
    $Process = Start-Process @Options
    $null = $Process.Handle # Keep the handle open so that ExitCode stays readable.
    $script:Started += $Process
    return $Process
}

function Get-Errors([string]$Name) {
    return "$(Get-Content (Join-Path $Temp "$Name.err") -Raw)" # An empty file reads as null.
}

try {
    # A short haul in the game's own log format, read through a Windows path.
    $env:APPDATA = Join-Path $Temp "settings"
    $env:STAR_MAP_GAME_LOG = Join-Path $Temp "Game.log"
    Set-Content $env:STAR_MAP_GAME_LOG @(
        '<2026-12-23T08:54:11.160Z> [Notice] <CLocalMissionPhaseMarker::CreateMarker> Creating objective marker: missionId [run-1], generator name [RedWind_Hauling], contract [HaulCargo_Test], contractDefinitionId[d-1], objectiveId [dropoff_run-1_0], markerEntityId [3], position [x: 1, y: 2, z: 3]'
        '<2026-12-23T09:47:02.462Z> [Notice] <ObjectiveUpserted> Received ObjectiveUpserted push message for: mission_id run-1 - objective_id dropoff_run-1_0 - state MISSION_OBJECTIVE_STATE_COMPLETED - created 0 - flags=ShowInLog| [Team_GameServices][Missions]'
    )

    $Port = Get-FreePort
    $env:STAR_MAP_PORT = $Port
    $Url = "http://127.0.0.1:$Port"
    $First = Start-App "first"
    $Page = $null
    $Loaded = Wait-Until {
        try { $script:Page = Invoke-WebRequest "$Url/" -UseBasicParsing -TimeoutSec 2; $true } catch { $false }
    }
    Check $Loaded "the app serves its page"
    Check ($Page.Content.Contains("<title>Star Map Companion</title>")) "the page is the companion"
    Check ("$($Page.Headers['X-Frame-Options'])" -eq "DENY") "the page cannot be framed"
    $Log = Invoke-RestMethod "$Url/api/logged-hauls"
    Check ($Log.hauls.Count -eq 1 -and $Log.hauls[0].deliveries[0].completed) "Game.log hauls and completed stops are read"

    $Second = Start-App "second"
    Check ($Second.WaitForExit(20000)) "a second launch exits"
    Check ($Second.ExitCode -eq 0) "a second launch succeeds (exit code $($Second.ExitCode))"
    $Headless = Start-App "headless" @("--no-tray")
    Check ($Headless.WaitForExit(20000) -and $Headless.ExitCode -eq 1) "a second --no-tray launch reports an error"
    Check ((Get-Errors "headless").Contains("already running at $Url")) "the error says the app is already running"
    Check (-not $First.HasExited) "the first launch keeps running"
    Check (-not (Get-Errors "first").Contains("System tray unavailable")) "the tray icon was created"
    foreach ($Name in "first", "second") {
        Check (-not (Get-Errors $Name).Contains("Could not open the browser")) "Windows accepted the browser request ($Name launch)"
    }

    # Another program that holds the port and never answers.
    $Other = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)
    $Other.Start()
    try {
        $env:STAR_MAP_PORT = $Other.LocalEndpoint.Port
        $Blocked = Start-App "blocked"
        $Shown = Wait-Until { $Blocked.Refresh(); $Blocked.HasExited -or $Blocked.MainWindowHandle -ne 0 }
        Check ($Shown -and -not $Blocked.HasExited) "a port conflict shows a message"
        Check ($Blocked.MainWindowTitle -eq "Star Map Companion") "the message is titled (got '$($Blocked.MainWindowTitle)')"
        $null = $Blocked.CloseMainWindow()
        Check ($Blocked.WaitForExit(10000)) "closing the message ends the app"
        Check ($Blocked.ExitCode -eq 1) "a port conflict exits with an error"
        Check ((Get-Errors "blocked").Contains("STAR_MAP_PORT")) "the error explains how to change the port"
    } finally {
        $Other.Stop()
    }
    Write-Host "All launch checks passed."
} catch {
    foreach ($File in Get-ChildItem $Temp -Include *.out, *.err -Recurse) {
        Write-Host "--- $($File.Name)"
        Get-Content $File.FullName | Write-Host
    }
    throw
} finally {
    $Started | Where-Object { -not $_.HasExited } | Stop-Process -Force
}
