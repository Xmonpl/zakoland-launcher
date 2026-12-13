#ifndef AppVersion
  #error AppVersion must be provided
#endif
[Setup]
AppId={{D9A27890-E90C-4702-B9B5-BA9B1C3BDCE9}
AppName=Zakoland Launcher
AppVersion={#AppVersion}
AppPublisher=Zakoland
AppPublisherURL=https://zakoland.pl
DefaultDirName={localappdata}\Programs\Zakoland Launcher
DefaultGroupName=Zakoland Launcher
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir={#OutputDir}
OutputBaseFilename=ZakolandLauncher-{#AppVersion}-windows-x64-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\app\ZakolandLauncher.exe
SetupIconFile=..\assets\icons\zakoland.ico
CloseApplications=yes
RestartApplications=no
SetupLogging=yes

[Languages]
Name: "polish"; MessagesFile: "compiler:Languages\Polish.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Utwórz skrót na pulpicie"; Flags: unchecked

[Files]
; Keep Inno's uninstaller outside the directory replaced by the self-updater.
Source: "{#SourceDir}\*"; DestDir: "{app}\app"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\Zakoland Launcher"; Filename: "{app}\app\ZakolandLauncher.exe"; WorkingDir: "{app}\app"
Name: "{group}\Odinstaluj Zakoland Launcher"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Zakoland Launcher"; Filename: "{app}\app\ZakolandLauncher.exe"; WorkingDir: "{app}\app"; Tasks: desktopicon

[Run]
Filename: "{app}\app\ZakolandLauncher.exe"; Description: "Uruchom Zakoland Launcher"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; Include files introduced by later automatic updates, while keeping game data outside {app}.
Type: filesandordirs; Name: "{app}\app"
; Update stages the self-updater leaves next to app\ (it cannot delete its own while running).
Type: filesandordirs; Name: "{app}\.zakoland-update-*"
