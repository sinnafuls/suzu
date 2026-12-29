; Built by package.ps1, which passes Version, Root, Bin and OutDir.
;
; It only copies the app. The audio engine is installed from Suzu's Settings,
; after a question that says what it changes. Uninstalling takes it out first.

[Setup]
; Never change this: it is how an update finds the copy to replace.
AppId={{3B0E6C52-9D1F-4C7A-8E25-50F1A9C4D6B8}
AppName=Suzu
AppVersion={#Version}
AppVerName=Suzu {#Version}
AppPublisher=Suzu contributors
VersionInfoVersion={#Version}
VersionInfoProductName=Suzu
VersionInfoDescription=Suzu setup
; Always here: Suzu starts suzu-setup.exe as administrator, so programs without
; those rights must not be able to replace it. The engine is one folder up, so
; that suzu-setup.exe never has to replace or delete itself.
DefaultDirName={commonpf64}\Suzu\App
DisableDirPage=yes
UsePreviousAppDir=no
DisableProgramGroupPage=yes
PrivilegesRequired=admin
; The user's own startup entry is removed when uninstalling.
UsedUserAreasWarning=no
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Windows 11.
MinVersion=10.0.22000
; The window and the tray icon both hold this. Setup asks to close them.
AppMutex=Suzu-running
SetupIconFile={#Root}\assets\suzu.ico
UninstallDisplayIcon={app}\suzu.exe
UninstallDisplayName=Suzu
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
OutputDir={#OutDir}
OutputBaseFilename=suzu-{#Version}-setup

[Files]
Source: "{#Bin}\suzu.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bin}\suzu-setup.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bin}\suzu_apo.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Root}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Root}\LICENSE-MIT"; DestDir: "{app}"; DestName: "LICENSE-MIT.txt"; Flags: ignoreversion
Source: "{#Root}\LICENSE-APACHE"; DestDir: "{app}"; DestName: "LICENSE-APACHE.txt"; Flags: ignoreversion
Source: "{#Root}\THIRD-PARTY.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Suzu"; Filename: "{app}\suzu.exe"

[Run]
Filename: "{app}\suzu.exe"; Description: "Open Suzu"; Flags: nowait postinstall skipifsilent runasoriginaluser

[Messages]
FinishedLabel=Suzu is ready to open. To hear an EQ, open Settings in Suzu and press Install next to "Audio engine". Until then nothing about your sound has changed.
FinishedLabelNoIcons=Suzu is ready to open. To hear an EQ, open Settings in Suzu and press Install next to "Audio engine". Until then nothing about your sound has changed.
ConfirmUninstall=Remove %1 and its audio engine? All sound stops for a few seconds, and without the EQ music can be louder. Your profiles are kept.
UninstalledAll=%1 was removed. Your profiles are still in %%APPDATA%%\Suzu, and the backup of the audio settings in C:\Program Files\Suzu\backup.

; There is no [UninstallDelete] section on purpose: only installed files go.

[Code]
const
  RunKey = 'SOFTWARE\Microsoft\Windows\CurrentVersion\Run';

{ Without its files, an engine that is still in use could not be taken out. }
procedure RemoveEngine;
var
  Code: Integer;
begin
  if Exec(ExpandConstant('{app}\suzu-setup.exe'), 'uninstall --apply', '', SW_HIDE, ewWaitUntilTerminated, Code)
    and (Code = 0) then
    Exit;
  SuppressibleMsgBox('The audio engine could not be taken out, so nothing was removed.' + #13#10#13#10 +
    'The reason is in ' + ExpandConstant('{commonpf64}\Suzu\setup.log') + '. Restart Windows and try again.',
    mbCriticalError, MB_OK, IDOK);
  Abort;
end;

{ Only the entry that starts this copy. }
procedure RemoveStartup;
var
  Command: String;
begin
  if RegQueryStringValue(HKEY_CURRENT_USER, RunKey, 'Suzu', Command)
    and (Pos(Lowercase(ExpandConstant('"{app}\suzu.exe"')), Lowercase(Command)) = 1) then
    RegDeleteValue(HKEY_CURRENT_USER, RunKey, 'Suzu');
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
begin
  if Step = usUninstall then
  begin
    RemoveEngine;
    RemoveStartup;
  end;
end;
