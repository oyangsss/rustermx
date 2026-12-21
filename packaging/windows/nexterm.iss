; Inno Setup script for the NexTerm installer (Windows 10/11 x64).
;
; Built by packaging/windows/package.ps1:
;   ISCC.exe /DAppVersion=0.1.0 /DSourceDir=<staging> /DOutputDir=<dist> nexterm.iss
;
; * Installs for the current user by default (no administrator rights);
;   "Install for all users" is offered in a dialog and then needs elevation.
; * Start menu shortcut, optional desktop shortcut, uninstaller in
;   "Apps & features".
; * Settings, sessions and saved passwords are NOT removed on uninstall:
;   they live in %APPDATA%\NexTerm and in Windows Credential Manager, and a
;   reinstall picks them up again. The uninstaller says where they are.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SourceDir
  #define SourceDir "..\..\dist\staging"
#endif
#ifndef OutputDir
  #define OutputDir "..\..\dist"
#endif

[Setup]
; Never change AppId: upgrades and uninstall rely on it.
AppId={{4ACEAC07-A81B-46D8-B605-A5CE41DA1360}
AppName=NexTerm
AppVersion={#AppVersion}
AppVerName=NexTerm {#AppVersion}
AppPublisher=The NexTerm developers
VersionInfoVersion={#AppVersion}
VersionInfoProductName=NexTerm
VersionInfoDescription=NexTerm installer
DefaultDirName={autopf}\NexTerm
DefaultGroupName=NexTerm
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
LicenseFile={#SourceDir}\LICENSE.txt
SetupIconFile=..\..\assets\icons\nexterm.ico
UninstallDisplayIcon={app}\nexterm.exe
UninstallDisplayName=NexTerm {#AppVersion}
OutputDir={#OutputDir}
OutputBaseFilename=nexterm-{#AppVersion}-windows-x86_64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; Close a running NexTerm before files are replaced.
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceDir}\nexterm.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\USER_GUIDE.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\CHANGELOG.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\Inter-OFL.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\JetBrainsMono-OFL.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\font-licenses\*"; DestDir: "{app}\font-licenses"; Flags: ignoreversion

[Icons]
Name: "{group}\NexTerm"; Filename: "{app}\nexterm.exe"; Comment: "SSH, SFTP and FTP client"
Name: "{group}\NexTerm user guide"; Filename: "{app}\USER_GUIDE.md"
Name: "{autodesktop}\NexTerm"; Filename: "{app}\nexterm.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\nexterm.exe"; Description: "{cm:LaunchProgram,NexTerm}"; Flags: nowait postinstall skipifsilent

[Code]
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if (CurUninstallStep = usPostUninstall) and not UninstallSilent then
    MsgBox('NexTerm was removed. Your settings and sessions are kept in ' +
      ExpandConstant('{userappdata}') + '\NexTerm, and saved passwords in ' +
      'Windows Credential Manager (entries named "NexTerm"). Delete them ' +
      'yourself if you no longer need them.', mbInformation, MB_OK);
end;
