$ErrorActionPreference = 'Stop'
$root = Join-Path $env:RUNNER_TEMP 'pack-smoke'
$install = Join-Path $root 'install'
New-Item -ItemType Directory -Force $root | Out-Null
$installer = Get-Item desktop/target/release/bundle/nsis/*.exe
$setup = Start-Process $installer.FullName -ArgumentList "/S /D=$install" -PassThru -Wait
if ($setup.ExitCode -ne 0) { throw "Installer exited with $($setup.ExitCode)" }
$bin = Join-Path $install 'collie-pack.exe'
foreach ($name in 'colliesocket', 'collie-whistle', 'collie-barkup', 'pack-tunnel', 'cloudflared') {
    if (!(Test-Path "$install/$name.exe")) { throw "Missing $name" }
}
$endpoint = [System.Net.Sockets.UnixDomainSocketEndPoint]::new("$env:LOCALAPPDATA\im.collie.Pack\supervisor.sock")
function Invoke-Pack($command) {
    $socket = [System.Net.Sockets.Socket]::new('Unix', 'Stream', 'Unspecified')
    try {
        $socket.ReceiveTimeout = 15000
        $socket.Connect($endpoint)
        $stream = [System.Net.Sockets.NetworkStream]::new($socket)
        $data = [Text.Encoding]::UTF8.GetBytes((ConvertTo-Json $command -Compress) + [char]10)
        $stream.Write($data, 0, $data.Length)
        $result = [IO.StreamReader]::new($stream).ReadLine() | ConvertFrom-Json
        if (!$result.ok) { throw "Pack command failed: $($result.error)" }
        return $result
    } finally { $socket.Dispose() }
}
# Exercise the installed daemon directly first so startup errors reach CI.
$daemonLog = Join-Path $root 'daemon.stderr'
$stateRoot = Join-Path $env:LOCALAPPDATA 'im.collie.Pack'
Write-Host "State directory existed before startup: $(Test-Path $stateRoot)"
$daemon = Start-Process $bin -ArgumentList daemon -RedirectStandardError $daemonLog -PassThru
try {
    $deadline = (Get-Date).AddSeconds(30)
    do {
        if ($daemon.HasExited) {
            if (Test-Path $stateRoot) { Write-Host "State directory security descriptor: $((Get-Acl $stateRoot).Sddl)" }
            throw "Installed daemon exited with $($daemon.ExitCode): $(Get-Content $daemonLog -Raw)"
        }
        try { $direct = (Invoke-Pack @{cmd='status'}).ok } catch { Start-Sleep -Milliseconds 250 }
    } until ($direct -or (Get-Date) -gt $deadline)
    if (!$direct) { throw 'Installed daemon did not answer the control socket' }
    Invoke-Pack @{cmd='stop'} | Out-Null
    if (!$daemon.WaitForExit(20000)) { throw 'Installed daemon did not stop' }
} finally {
    if (!$daemon.HasExited) { $daemon.Kill() }
}
$windowLog = Join-Path $root 'window.stderr'
$window = Start-Process $bin -RedirectStandardError $windowLog -PassThru
try {
    $deadline = (Get-Date).AddSeconds(90)
    do {
        if ($window.HasExited) { throw 'Pack window exited before supervisor startup' }
        try { $status = (Invoke-Pack @{cmd='status'}).status } catch { Start-Sleep -Milliseconds 500 }
    } until ($status -or (Get-Date) -gt $deadline)
    if (!$status) { throw "Supervisor did not answer the window launch: $(Get-Content $windowLog -Raw)" }
    $window.Kill()
    $window.WaitForExit()
    Invoke-Pack @{cmd='set_local_provider';enabled=$true} | Out-Null
    Invoke-Pack @{cmd='set_barkup';enabled=$true} | Out-Null
    $deadline = (Get-Date).AddSeconds(45)
    do {
        $status = (Invoke-Pack @{cmd='status'}).status
        if ($status.whistle.responding -and $status.barkup.service.responding -and $status.devices_verified) { break }
        Start-Sleep -Milliseconds 500
    } until ((Get-Date) -gt $deadline)
    if (!$status.whistle.responding -or !$status.barkup.service.responding -or !$status.devices_verified) {
        if (!$status.devices_verified) {
            $config = Join-Path $stateRoot 'colliesocket/config.toml'
            $relayOutput = & "$install/colliesocket.exe" -c $config enrollment status 2>&1
            $relayExit = $LASTEXITCODE
            $reason = 'unclassified'
            foreach ($code in 'unsafe_secret_file', 'invalid_configuration', 'invalid_secret_file', 'state_unavailable', 'unsafe_state_path') {
                if ($relayOutput -match $code) { $reason = $code; break }
            }
            Write-Host "Direct relay status exit=$relayExit reason=$reason"
        }
        throw "Relay devices verified=$($status.devices_verified), Whistle ready=$($status.whistle.responding) state=$($status.whistle.state), Barkup ready=$($status.barkup.service.responding) state=$($status.barkup.service.state)"
    }
    Invoke-Pack @{cmd='barkup_pair_create'} | Out-Null
} finally {
    if (!$window.HasExited) { $window.Kill() }
    if ($status) {
        try { Invoke-Pack @{cmd='stop'} | Out-Null } catch { Write-Warning $_ }
    }
}
