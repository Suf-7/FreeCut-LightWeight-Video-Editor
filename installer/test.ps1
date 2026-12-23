# Installs FreeCut silently, checks everything it should add, then uninstalls and checks it is gone.
param([Parameter(Mandatory)][string]$Setup)
$ErrorActionPreference = 'Stop'
$app = "$env:LOCALAPPDATA\Programs\FreeCut"
$data = "$env:LOCALAPPDATA\FreeCut"
$link = "$([Environment]::GetFolderPath('Programs'))\FreeCut.lnk"
$entry = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{6E0B7C1D-93A4-4C58-9F0E-2B7D5A41C8F3}_is1'
$open = 'HKCU:\Software\Classes\FreeCut.Project\shell\open\command'
function Assert-That($ok, $what) { if (-not $ok) { throw "FAILED: $what" }; "ok  $what" }
if (Test-Path $entry) { throw 'FreeCut is already installed here. Uninstall it before running this test.' }

$p = Start-Process (Resolve-Path $Setup) '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART' -Wait -PassThru
Assert-That ($p.ExitCode -eq 0) 'installs'
Assert-That (Test-Path "$app\FreeCut.exe") 'program is in place'
Assert-That ((New-Object -ComObject WScript.Shell).CreateShortcut($link).TargetPath -eq "$app\FreeCut.exe") 'Start menu shortcut opens it'
Assert-That (Test-Path $entry) 'listed in Settings > Apps'
Assert-That ((Get-ItemProperty $open).'(default)' -like "*$app\FreeCut.exe*%1*") '.fcut files open with it'
$h = Start-Process "$app\FreeCut.exe" '--help' -Wait -PassThru
Assert-That ($h.ExitCode -eq 0) 'program runs'

New-Item -ItemType Directory -Force "$data\stills", "$data\cache" | Out-Null
Set-Content "$data\stills\installer-test.txt" 'keep'
Start-Process "$app\unins000.exe" '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART' -Wait
# The uninstaller finishes from a copy of itself.
foreach ($i in 1..40) { if (-not (Test-Path $app)) { break }; Start-Sleep -Milliseconds 250 }
Assert-That (-not (Test-Path $app)) 'uninstall removes the program'
Assert-That (-not (Test-Path $link)) 'and the shortcut'
Assert-That (-not (Test-Path $entry)) 'and the Settings entry'
Assert-That (-not (Test-Path $open)) 'and the file type'
Assert-That (-not (Test-Path "$data\cache")) 'and the cache'
Assert-That (Test-Path "$data\stills\installer-test.txt") 'but keeps freeze-frame pictures'
Remove-Item "$data\stills\installer-test.txt"
