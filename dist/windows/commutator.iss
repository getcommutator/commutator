; The per-user Windows installer (Inno Setup 6), built by .github/workflows/windows.yml:
;   iscc /DAppVersion=<version> /DSourceDir=<folder with commutator.exe and commutator-update.json> /DOutputDir=<out> dist\windows\commutator.iss
; Per user, no admin rights: the app updates itself in place (crates/update/src/windows.rs), so the folder must be
; the user's. commutator-update.json marks it update-managed, and the updater keeps the uninstall entry's
; DisplayVersion current through AppId below (its UNINSTALL_KEY).

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SourceDir
  #define SourceDir "..\..\target\dist\Commutator"
#endif
#ifndef OutputDir
  #define OutputDir "..\..\target\dist"
#endif

[Setup]
AppId={{AD5DEC34-E254-467B-8F24-8127EBAF4DA6}
AppName=Commutator
AppVersion={#AppVersion}
AppPublisher=Commutator
AppPublisherURL=https://commutator.freethinkel.dev/
DefaultDirName={localappdata}\Programs\Commutator
DisableProgramGroupPage=yes
DisableDirPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutputDir}
OutputBaseFilename=Commutator-{#AppVersion}-windows-setup
SetupIconFile=commutator.ico
UninstallDisplayIcon={app}\commutator.exe
WizardStyle=modern
Compression=lzma2
SolidCompression=yes
CloseApplications=yes

[Tasks]
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceDir}\commutator.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\commutator-update.json"; DestDir: "{app}"

[Icons]
Name: "{autoprograms}\Commutator"; Filename: "{app}\commutator.exe"
Name: "{autodesktop}\Commutator"; Filename: "{app}\commutator.exe"; Tasks: desktopicon

[Registry]
; commutator:// conversation links, as on macOS (CFBundleURLTypes)
Root: HKCU; Subkey: "Software\Classes\commutator"; ValueType: string; ValueData: "URL:Commutator"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\commutator"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\commutator\DefaultIcon"; ValueType: string; ValueData: """{app}\commutator.exe"",0"
Root: HKCU; Subkey: "Software\Classes\commutator\shell\open\command"; ValueType: string; ValueData: """{app}\commutator.exe"" ""%1"""

[Run]
Filename: "{app}\commutator.exe"; Description: "{cm:LaunchProgram,Commutator}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; what updates leave beside the exe: commutator.exe.old, commutator-version, staging folders
Type: filesandordirs; Name: "{app}"
