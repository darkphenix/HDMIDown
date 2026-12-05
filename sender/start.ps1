# Lance l'émetteur HDMIDown sur le PC A : serveur local (127.0.0.1:8765) + Edge
# en kiosque plein écran sur l'écran HDMI (le premier écran non principal).
#   start.ps1 [-Page send.html]
param([string]$Page = 'send.html')
$d = Split-Path -Parent $MyInvocation.MyCommand.Path
New-Item -ItemType Directory -Force "$d\files" | Out-Null
if (-not (Test-Path "$d\cmd.json")) { '{"mode":"idle"}' | Set-Content -Encoding ascii "$d\cmd.json" }
if (-not (Get-CimInstance Win32_Process -Filter "Name='python.exe'" | Where-Object { $_.CommandLine -like '*http.server 8765*' })) {
  Start-Process python -ArgumentList '-m','http.server','8765','--bind','127.0.0.1' -WorkingDirectory $d -WindowStyle Hidden
  Start-Sleep -Milliseconds 800
}
# Position de l'écran HDMI, lue dans un processus neuf (la liste des écrans est
# figée dans un PowerShell qui tourne depuis longtemps).
$pos = powershell -NoProfile -Command "Add-Type -AssemblyName System.Windows.Forms; `$s = [System.Windows.Forms.Screen]::AllScreens | Where-Object { -not `$_.Primary } | Select-Object -First 1; if (`$s) { '{0},{1}' -f `$s.Bounds.X, `$s.Bounds.Y } else { '0,0' }"
Get-CimInstance Win32_Process -Filter "Name='msedge.exe'" | Where-Object { $_.CommandLine -like '*hdmidown-edge*' } |
  ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
Start-Sleep -Milliseconds 800
$edge = "C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"
Start-Process $edge -ArgumentList '--kiosk',"http://127.0.0.1:8765/$Page",'--edge-kiosk-type=fullscreen',"--window-position=$pos",
  "--user-data-dir=$env:TEMP\hdmidown-edge",'--no-first-run','--disable-features=Translate'
"émetteur lancé sur l'écran en $pos ($Page)"
