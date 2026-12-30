#ifndef AppVersion
  #error Pass /DAppVersion with the Cargo package version.
#endif

#define AppName "iRacing Shot Planner"
#define AppExe "iracing-shot-planner.exe"

[Setup]
AppId={{C9181669-30EB-4404-AB51-BB5EA19C4C09}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=Jordessey
AppPublisherURL=https://shotplanner.jsharplin.online/
AppUpdatesURL=https://shotplanner.jsharplin.online/#download
DefaultDirName={localappdata}\Programs\{#AppName}
SetupIconFile=..\assets\shot-planner.ico
UninstallDisplayIcon={app}\{#AppExe}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
SetupArchitecture=x64
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
MinVersion=10.0
OutputDir=..\dist
OutputBaseFilename=iracing-shot-planner-{#AppVersion}-windows-x64-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Files]
Source: "..\target\x86_64-pc-windows-msvc\release\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"
