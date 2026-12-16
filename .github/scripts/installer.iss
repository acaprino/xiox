; Xiox's release requests elevation. Keep the executable and its adjacent preferences
; under Program Files, even when upgrading an older per-user installation.
; .github\scripts\build.mjs builds it with Inno Setup 6 into release\installer\<App>-<Version>-setup.exe:
;   ISCC /DApp=<name> /DVersion=<x.y.z> /DExe=<main program> /DSource=<release folder> /O<output folder> installer.iss

#ifndef App
  #error App is missing: /DApp=<name>
#endif
#ifndef Version
  #error Version is missing: /DVersion=<x.y.z>
#endif
#ifndef Exe
  #error Exe is missing: /DExe=<main program>
#endif
#ifndef Source
  #error Source is missing: /DSource=<release folder>
#endif

[Setup]
; One id per app, never changed: a new version installs over the old one, in its folder.
AppId=acaprino.{#App}
AppName={#App}
AppVersion={#Version}
AppVerName={#App} {#Version}
AppPublisher=Alfio Caprino
PrivilegesRequired=admin
UsePreviousAppDir=no
DisableDirPage=yes
DefaultDirName={commonpf}\{#App}
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputBaseFilename={#App}-{#Version}-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\{#Exe}
; A program of the install folder still running is closed (Restart Manager) before its files are replaced.
CloseApplications=yes
RestartApplications=no

[Code]
function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if CompareText(ExpandConstant('{app}'), ExpandConstant('{commonpf}\{#App}')) <> 0 then
    Result := 'Install {#App} in its Program Files folder.';
end;

procedure SetAdminOwner(Dir: String);
var
  Code: Integer;
begin
  if not Exec(ExpandConstant('{sys}\icacls.exe'), '"' + Dir + '" /setowner *S-1-5-32-544 /L /Q',
              '', SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 0) then
    RaiseException('Cannot protect the Xiox installation folder.');
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
  begin
    SetAdminOwner(ExpandConstant('{app}'));
    SetAdminOwner(ExpandConstant('{app}\profiles'));
  end;
end;

[Tasks]
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Dirs]
; Its presence distinguishes this installation from a portable copy.
Name: "{app}\profiles"

[Files]
Source: "{#Source}\*"; Excludes: "\installer\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\{#App}"; Filename: "{app}\{#Exe}"
Name: "{autodesktop}\{#App}"; Filename: "{app}\{#Exe}"; Tasks: desktopicon

[Run]
; shellexec: a program that asks for administrator rights starts through UAC.
Filename: "{app}\{#Exe}"; Description: "{cm:LaunchProgram,{#App}}"; Flags: nowait postinstall skipifsilent shellexec

; A tray program of its own (Xiox's xiox-sentinel.exe): asked to close before its file is removed, and its start at
; sign-in goes with it.
#define Sentinel "xiox-sentinel.exe"
#ifdef Sentinel
[UninstallRun]
Filename: "{app}\{#Sentinel}"; Parameters: "--quit"; Flags: runhidden skipifdoesntexist; RunOnceId: "quit-sentinel"

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "{#App}"; Flags: uninsdeletevalue dontcreatekey
#endif
