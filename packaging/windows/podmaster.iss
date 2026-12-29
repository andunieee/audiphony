; The installer (Inno Setup 6), built by setup.ps1. For one user without admin rights, or for everybody.
[Setup]
AppId={{B6A0C7D2-51E9-4C3A-9F27-6D0E8A4B13F5}
AppName=Podmaster
AppVersion={#Version}
AppPublisher=andunie
AppPublisherURL=https://github.com/andunieee/podmaster
DefaultDirName={autopf}\Podmaster
DefaultGroupName=Podmaster
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#Output}
OutputBaseFilename=podmaster-{#Version}-setup
SetupIconFile=podmaster.ico
UninstallDisplayIcon={app}\podmaster.ico
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Files]
Source: "{#App}\*"; DestDir: "{app}"; Flags: ignoreversion
Source: "podmaster.ico"; DestDir: "{app}"; Flags: ignoreversion

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked

[Icons]
Name: "{group}\Podmaster"; Filename: "{app}\podmaster.exe"; IconFilename: "{app}\podmaster.ico"
Name: "{group}\Uninstall Podmaster"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Podmaster"; Filename: "{app}\podmaster.exe"; IconFilename: "{app}\podmaster.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\podmaster.exe"; Description: "Launch Podmaster"; Flags: nowait postinstall skipifsilent
