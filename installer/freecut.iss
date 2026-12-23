; Builds FreeCut-Setup.exe. From the project folder, after `cargo build --release`:
;   ISCC installer\freecut.iss
; Installs for the current user only, so it never asks for administrator rights.

#define Exe "..\target\release\freecut.exe"
#define Version GetVersionNumbersString(Exe)
#if Version == ""
  ; Built without a resource compiler, so the program carries no version.
  #define Version "0.0.0"
#endif

[Setup]
; Never change AppId: it is how a new version finds and replaces the old one.
AppId={{6E0B7C1D-93A4-4C58-9F0E-2B7D5A41C8F3}
AppName=FreeCut
AppVersion={#Version}
AppVerName=FreeCut
AppPublisher=Suf-7
AppPublisherURL=https://github.com/Suf-7/FreeCut-LightWeight-Video-Editor
VersionInfoVersion={#Version}
DefaultDirName={localappdata}\Programs\FreeCut
PrivilegesRequired=lowest
DisableProgramGroupPage=yes
DisableDirPage=auto
; The program holds this while its window is open.
AppMutex=FreeCutVideoEditor
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
ChangesAssociations=yes
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\FreeCut.exe
UninstallDisplayName=FreeCut
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
OutputDir=..\target\installer
OutputBaseFilename=FreeCut-Setup

[Tasks]
Name: desktop; Description: "Add a desktop shortcut"; Flags: unchecked
Name: projects; Description: "Open .fcut projects with FreeCut"

[Files]
Source: "{#Exe}"; DestDir: "{app}"; DestName: "FreeCut.exe"; Flags: ignoreversion
Source: "..\assets\icon.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\FreeCut"; Filename: "{app}\FreeCut.exe"; IconFilename: "{app}\icon.ico"
Name: "{autodesktop}\FreeCut"; Filename: "{app}\FreeCut.exe"; IconFilename: "{app}\icon.ico"; Tasks: desktop

[Registry]
Root: HKCU; Subkey: "Software\Classes\.fcut"; ValueType: string; ValueData: "FreeCut.Project"; Flags: uninsdeletevalue uninsdeletekeyifempty; Tasks: projects
Root: HKCU; Subkey: "Software\Classes\FreeCut.Project"; ValueType: string; ValueData: "FreeCut project"; Flags: uninsdeletekey; Tasks: projects
Root: HKCU; Subkey: "Software\Classes\FreeCut.Project\DefaultIcon"; ValueType: string; ValueData: "{app}\icon.ico"; Tasks: projects
Root: HKCU; Subkey: "Software\Classes\FreeCut.Project\shell\open\command"; ValueType: string; ValueData: """{app}\FreeCut.exe"" ""%1"""; Tasks: projects

[Run]
Filename: "{app}\FreeCut.exe"; Description: "Open FreeCut"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; Only what FreeCut can make or download again. Settings, the autosave and freeze-frame pictures
; stay, because saved projects use those pictures.
Type: filesandordirs; Name: "{localappdata}\FreeCut\cache"
Type: filesandordirs; Name: "{localappdata}\FreeCut\colour"
Type: filesandordirs; Name: "{localappdata}\FreeCut\ffmpeg"
Type: dirifempty; Name: "{localappdata}\FreeCut"
