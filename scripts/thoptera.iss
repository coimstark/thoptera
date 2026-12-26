; The Windows installer. package-thoptera-windows.ps1 passes Version, Stage, Output and Name.
; It installs for the current user, so it needs no administrator. Uninstalling keeps the
; profile: connections and history belong to the user.
[Setup]
AppId=uk.coim.thoptera
AppName=Thoptera
AppVersion={#Version}
AppPublisher=COIM
AppPublisherURL=https://github.com/coimstark/thoptera
DefaultDirName={autopf}\Thoptera
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog commandline
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
SetupIconFile=..\app-icon\thoptera.ico
LicenseFile={#Stage}\notices\LICENSE
OutputDir={#Output}
OutputBaseFilename={#Name}
UninstallDisplayIcon={app}\thoptera.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Tasks]
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "{#Stage}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{autoprograms}\Thoptera"; Filename: "{app}\thoptera.exe"
Name: "{autodesktop}\Thoptera"; Filename: "{app}\thoptera.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\thoptera.exe"; Description: "{cm:LaunchProgram,Thoptera}"; Flags: nowait postinstall skipifsilent
