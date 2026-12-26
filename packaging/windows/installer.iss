; Makes dist\Veil-v1.2.3-windows-x64-setup.exe of target\release\veil.exe, with Inno Setup 7:
;   ISCC.exe packaging\windows\installer.iss
; It installs Veil for one person, who does not have to be an administrator.

#define Program "..\..\target\release\veil.exe"
#define Id "dev.fabrials.veil"

[Setup]
AppId={#Id}
AppName=Veil
AppVersion={#GetFileProductVersion(Program)}
AppPublisher=Fabrials
AppPublisherURL=https://github.com/grok-insider/veil
VersionInfoVersion={#GetVersionNumbersString(Program)}
SetupArchitecture=x64
MinVersion=10.0.19041
PrivilegesRequired=lowest
DefaultDirName={autopf}\Veil
DisableProgramGroupPage=yes
WizardStyle=modern dynamic
WizardSmallImageFile=msix\Assets\Square44x44Logo.targetsize-256_altform-unplated.png
SetupIconFile=..\..\crates\veil\assets\windows\veil.ico
UninstallDisplayName=Veil
UninstallDisplayIcon={app}\veil.exe
OutputDir=..\..\dist
OutputBaseFilename=Veil-v{#SetupSetting("AppVersion")}-windows-x64-setup
SolidCompression=yes

[Tasks]
; An update leaves this as it is in the settings.
Name: autostart; Description: "Start Veil with Windows"; Check: IsNew

[Files]
Source: "{#Program}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"

[Icons]
Name: "{autoprograms}\Veil"; Filename: "{app}\veil.exe"

[Run]
; Its shortcuts only work while it runs, and `setup` starts it as well.
Filename: "{app}\veil.exe"; Parameters: "setup"; Tasks: autostart; Flags: runhidden
Filename: "{app}\veil.exe"; Parameters: "daemon"; Tasks: not autostart; Check: IsNew or WasRunning; Flags: nowait

[UninstallRun]
Filename: "{app}\veil.exe"; Parameters: "setup --uninstall"; RunOnceId: "leave"; Flags: runhidden

[Code]
var
  Found, Ended: Boolean;

function InitializeSetup: Boolean;
begin
  Found := RegKeyExists(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{#Id}_is1');
  Result := True;
end;

function IsNew: Boolean;
begin
  Result := not Found;
end;

function WasRunning: Boolean;
begin
  Result := Ended;
end;

// Windows does not replace a program while it runs.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  // With the new one, since the one that runs can be anywhere.
  ExtractTemporaryFile('veil.exe');
  Ended := Exec(ExpandConstant('{tmp}\veil.exe'), 'stop', '', SW_HIDE, ewWaitUntilTerminated, Code)
    and (Code = 0);
  Result := '';
end;
