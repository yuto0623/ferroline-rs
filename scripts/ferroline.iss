#define AppTitle "Ferroline for Git"

[Setup]
AppId=FerrolineForGit
AppName={#AppTitle}
AppVersion={#AppVersion}
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\Ferroline
DisableProgramGroupPage=yes
UninstallDisplayName={#AppTitle}
UninstallDisplayIcon={app}\ferroline.exe
MinVersion=10.0
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
CloseApplicationsFilter=ferroline.exe
RestartApplications=no
WizardStyle=modern
SetupIconFile=..\assets\ferroline.ico
OutputBaseFilename=Ferroline-{#AppVersion}-windows-x64-setup

[Languages]
Name: "japanese"; MessagesFile: "compiler:Languages\Japanese.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Files]
Source: "{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\THIRD_PARTY_LICENSES.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppTitle}"; Filename: "{app}\ferroline.exe"; WorkingDir: "{app}"

[Run]
Filename: "{app}\ferroline.exe"; Description: "{cm:LaunchProgram,{#AppTitle}}"; Flags: nowait postinstall skipifsilent
