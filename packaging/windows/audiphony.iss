; The installer (Inno Setup 6), built by setup.ps1. For one user without admin rights, or for everybody.
[Setup]
AppId={{B6A0C7D2-51E9-4C3A-9F27-6D0E8A4B13F5}
AppName=Audiphony
AppVersion={#Version}
AppPublisher=andunie
AppPublisherURL=https://github.com/andunieee/audiphony
DefaultDirName={autopf}\Audiphony
DefaultGroupName=Audiphony
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#Output}
OutputBaseFilename=audiphony-{#Version}-setup
SetupIconFile=audiphony.ico
UninstallDisplayIcon={app}\audiphony.ico
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Files]
Source: "{#App}\*"; DestDir: "{app}"; Flags: ignoreversion
Source: "audiphony.ico"; DestDir: "{app}"; Flags: ignoreversion

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked

[Icons]
Name: "{group}\Audiphony"; Filename: "{app}\audiphony.exe"; IconFilename: "{app}\audiphony.ico"
Name: "{group}\Uninstall Audiphony"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Audiphony"; Filename: "{app}\audiphony.exe"; IconFilename: "{app}\audiphony.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\audiphony.exe"; Description: "Launch Audiphony"; Flags: nowait postinstall skipifsilent
