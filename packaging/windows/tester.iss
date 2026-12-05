#ifndef AppVersion
  #define AppVersion "0.1.4"
#endif

#define TesterBinary GetEnv("MIMICORD_TESTER_EXE")
#if TesterBinary == ""
  #define TesterBinary "..\..\target\release\mimicord-gui.exe"
#endif

[Setup]
AppId=MimicordOfflineTester
AppName=Mimicord {#AppVersion} Tester
AppVerName=Mimicord {#AppVersion} Tester
AppVersion={#AppVersion}
VersionInfoVersion={#AppVersion}
VersionInfoProductName=Mimicord {#AppVersion} Tester Setup
DefaultDirName={localappdata}\Programs\Mimicord Tester
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
WizardStyle=modern
SetupIconFile=mimicord.ico
UninstallDisplayIcon={app}\mimicord-gui.exe
OutputDir=..\..\dist\windows\setup
OutputBaseFilename=Mimicord-{#AppVersion}-Tester
Compression=lzma2
SolidCompression=yes

[Files]
Source: "{#TesterBinary}"; DestDir: "{app}"; DestName: "mimicord-gui.exe"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\Mimicord {#AppVersion} Tester"; Filename: "{app}\mimicord-gui.exe"; WorkingDir: "{app}"
