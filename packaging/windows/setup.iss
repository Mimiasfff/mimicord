#ifndef AppVersion
  #define AppVersion "0.1.6"
#endif

#define MimicordBinary GetEnv("MIMICORD_RELEASE_EXE")
#if MimicordBinary == ""
  #define MimicordBinary "..\..\target\release\mimicord-gui.exe"
#endif

[Setup]
; Reuse the setup ID so installed tester builds can upgrade in place.
AppId=MimicordOfflineTester
AppName=Mimicord
AppVerName=Mimicord {#AppVersion}
AppVersion={#AppVersion}
VersionInfoVersion={#AppVersion}
VersionInfoProductName=Mimicord {#AppVersion} Setup
DefaultDirName={localappdata}\Programs\Mimicord
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
WizardStyle=modern
SetupIconFile=mimicord.ico
UninstallDisplayIcon={app}\mimicord-gui.exe
OutputDir=..\..\dist\windows\setup
OutputBaseFilename=Mimicord-{#AppVersion}-Setup
Compression=lzma2
SolidCompression=yes
RestartApplications=no

[Files]
Source: "{#MimicordBinary}"; DestDir: "{app}"; DestName: "mimicord-gui.exe"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\Mimicord"; Filename: "{app}\mimicord-gui.exe"; WorkingDir: "{app}"
