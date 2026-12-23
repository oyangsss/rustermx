; Inno Setup script for the RustermX installer (Windows 10/11 x64).
;
; Built by packaging/windows/package.ps1:
;   ISCC.exe /DAppVersion=0.2.0 /DSourceDir=<staging> /DOutputDir=<dist> rustermx.iss
;
; * Installs for the current user by default (no administrator rights);
;   "Install for all users" is offered in a dialog and then needs elevation.
; * Start menu shortcut, optional desktop shortcut, uninstaller in
;   "Apps & features".
; * Settings, sessions and saved passwords are NOT removed on uninstall:
;   they live in %APPDATA%\RustermX and in Windows Credential Manager, and a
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
AppId={{9D1E6B52-3C0F-4B7A-8E55-6F2A17C4D0B8}
AppName=RustermX
AppVersion={#AppVersion}
AppVerName=RustermX {#AppVersion}
AppPublisher=The RustermX developers
VersionInfoVersion={#AppVersion}
VersionInfoProductName=RustermX
VersionInfoDescription=RustermX installer
DefaultDirName={autopf}\RustermX
DefaultGroupName=RustermX
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Windows 10 1809 and Server 2019 are the first with ConPTY (local terminals).
MinVersion=10.0.17763
LicenseFile={#SourceDir}\LICENSE.txt
SetupIconFile=..\..\assets\icons\rustermx.ico
UninstallDisplayIcon={app}\rustermx.exe
UninstallDisplayName=RustermX {#AppVersion}
OutputDir={#OutputDir}
OutputBaseFilename=rustermx-{#AppVersion}-windows-x86_64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; Close a running RustermX before files are replaced.
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceDir}\rustermx.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\USER_GUIDE.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\CHANGELOG.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\THIRD-PARTY-LICENSES.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\Inter-OFL.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\JetBrainsMono-OFL.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\font-licenses\*"; DestDir: "{app}\font-licenses"; Flags: ignoreversion

[Icons]
Name: "{group}\RustermX"; Filename: "{app}\rustermx.exe"; Comment: "SSH, SFTP and FTP client"
Name: "{group}\RustermX user guide"; Filename: "{app}\USER_GUIDE.md"
Name: "{autodesktop}\RustermX"; Filename: "{app}\rustermx.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\rustermx.exe"; Description: "{cm:LaunchProgram,RustermX}"; Flags: nowait postinstall skipifsilent

[Code]
const
  // RustermX was called NexTerm before; its installer had this AppId.
  OldKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{4ACEAC07-A81B-46D8-B605-A5CE41DA1360}_is1';

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if FindWindowByWindowName('NexTerm') <> 0 then
    Result := 'NexTerm, the previous version of RustermX, is running. Close it and try again.';
end;

// Removes the previous version. Its settings and saved passwords stay:
// RustermX takes them over when it starts.
procedure CurStepChanged(CurStep: TSetupStep);
var
  Command: String;
  Code: Integer;
begin
  if (CurStep = ssPostInstall) and
     RegQueryStringValue(HKA, OldKey, 'QuietUninstallString', Command) then
    Exec('>', Command + ' /VERYSILENT /SUPPRESSMSGBOXES /NORESTART', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if (CurUninstallStep = usPostUninstall) and not UninstallSilent then
    MsgBox('RustermX was removed. Your settings and sessions are kept in ' +
      ExpandConstant('{userappdata}') + '\RustermX, and saved passwords in ' +
      'Windows Credential Manager (entries named "RustermX"). Delete them ' +
      'yourself if you no longer need them.', mbInformation, MB_OK);
end;
