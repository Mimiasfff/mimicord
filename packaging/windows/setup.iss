; Mimicord offline installer (Inno Setup 6).
;
; Installs the same files, folder and shortcuts as the online installer
; (mimicord-setup.exe), so the in-app "Update now" keeps working afterwards.
;
; Build the Windows binaries first (cargo build --locked --release --bins),
; then: ISCC.exe /DAppVersion=0.1.10 packaging\windows\setup.iss
; Set MIMICORD_BIN_DIR if the .exe files aren't in target\release.

#ifndef AppVersion
  #define AppVersion "0.1.10"
#endif

#define BinDir GetEnv("MIMICORD_BIN_DIR")
#if BinDir == ""
  #define BinDir "..\..\target\release"
#endif

[Setup]
; Kept from the earlier offline installers so they upgrade in place.
AppId=MimicordOfflineTester
AppName=Mimicord
AppVerName=Mimicord {#AppVersion}
AppVersion={#AppVersion}
AppPublisher=Mimiasfff
AppPublisherURL=https://github.com/Mimiasfff/mimicord
AppUpdatesURL=https://github.com/Mimiasfff/mimicord/releases
VersionInfoVersion={#AppVersion}
VersionInfoProductName=Mimicord {#AppVersion} Setup
; Same folder as mimicord-setup.exe uses; fixed so updates find the app.
DefaultDirName={localappdata}\Mimicord
UsePreviousAppDir=no
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
WizardStyle=modern
SetupIconFile=mimicord.ico
UninstallDisplayIcon={app}\mimicord-gui.exe
UninstallDisplayName=Mimicord
OutputDir=..\..\dist\windows\setup
OutputBaseFilename=Mimicord-{#AppVersion}-Setup
Compression=lzma2/max
SolidCompression=yes
CloseApplications=yes
RestartApplications=no

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Shortcuts:"

[InstallDelete]
; Before 0.1.6 the offline installer used a different folder.
Type: files; Name: "{localappdata}\Programs\Mimicord\mimicord-gui.exe"
Type: files; Name: "{localappdata}\Programs\Mimicord\unins000.exe"
Type: files; Name: "{localappdata}\Programs\Mimicord\unins000.dat"
Type: dirifempty; Name: "{localappdata}\Programs\Mimicord"

[Files]
Source: "{#BinDir}\mimicord-gui.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#BinDir}\mimicord.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#BinDir}\mimicord-setup.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
; The same shortcut paths the online installer creates, so there are no duplicates.
Name: "{userprograms}\Mimicord"; Filename: "{app}\mimicord-gui.exe"; WorkingDir: "{app}"
Name: "{userdesktop}\Mimicord"; Filename: "{app}\mimicord-gui.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\mimicord-gui.exe"; Description: "Start Mimicord"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: files; Name: "{app}\version.txt"

[Code]
// The updater reads version.txt to know what's installed.
procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
    SaveStringToFile(ExpandConstant('{app}\version.txt'), 'v{#AppVersion}', False);
end;
