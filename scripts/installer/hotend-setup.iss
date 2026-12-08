; Hotend's Setup for Windows, built with Inno Setup 7.
;
; Build, after build-payload.sh, with the payload and its SHA-256 from it:
;   ISCC.exe /DVersion=<x.y.z> /DPayload=<hotend-payload-....tar.gz> /DPayloadSha256=<hex>
;            /DRepo=<checkout> /O<output folder> scripts\installer\hotend-setup.iss
;
; What it does, per person, without administrator rights:
;   1. says what it downloads and from whom (Ubuntu 24.04 through WSL, Ubuntu's packages,
;      and Bambu Studio only if the person ticks it); there is no offline install;
;   2. asks for the hand-off folder (where Hotend puts files for Bambu Connect and
;      Explorer) and whether to download Bambu Studio;
;   3. on a first run has WSL install stock Ubuntu 24.04 as the distribution "Hotend"
;      without starting its own first-start questions; on a later run updates it in place
;      and refuses a distribution named Hotend that Setup did not make (no marker);
;   4. copies install-payload.sh and the payload into the hand-off folder's .hotend-setup
;      folder, and runs, as root inside the distribution: install-payload.sh, then
;      first_start.py configure, restarts the distribution, then first_start.py finish;
;   5. puts Hotend in the Start menu: WSL's windowless launcher for graphical programs
;      (wslg.exe) starts /opt/hotend/libexec/run hotend-desktop, so no console window
;      opens.
; Uninstall asks whether to delete the distribution with everything in it, and offers to
; export it first; otherwise the distribution stays.

#ifndef Version
  #error Pass /DVersion=<x.y.z>
#endif
#ifndef Payload
  #error Pass /DPayload=<payload archive>
#endif
#ifndef PayloadSha256
  #error Pass /DPayloadSha256=<the payload's SHA-256>
#endif
#ifndef Repo
  #error Pass /DRepo=<checkout>
#endif

#define Distro "Hotend"
#define SlicerVersion "02.09.01.70"
#define SlicerMegabytes "244"
#define SlicerSource "Bambu Lab's release page on GitHub (github.com/bambulab/BambuStudio)"
#define BambuConnectLink "https://wiki.bambulab.com/en/software/third-party-integration"

[Setup]
AppId={{6F1E3C52-8B0D-4C1E-9D3A-5B7E2F4A9C10}
AppName=Hotend
AppVersion={#Version}
AppPublisher=Andrey Kovalev
VersionInfoVersion={#Version}
DefaultDirName={localappdata}\Programs\Hotend
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.19041
LicenseFile={#Repo}\LICENSE
SetupIconFile={#Repo}\apps\desktop\src-tauri\icons\icon.ico
UninstallDisplayIcon={app}\hotend.ico
UninstallDisplayName=Hotend
OutputBaseFilename=Hotend-Setup-{#Version}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=no
SetupLogging=yes

[Files]
Source: "{#Repo}\apps\desktop\src-tauri\icons\icon.ico"; DestDir: "{app}"; DestName: "hotend.ico"
Source: "{#Repo}\LICENSE"; DestDir: "{app}"
Source: "{#Repo}\NOTICE"; DestDir: "{app}"
; Taken out to Setup's temporary folder by the code below, never installed as such.
Source: "{#Payload}"; DestName: "hotend-payload.tar.gz"; Flags: dontcopy nocompression
Source: "{#Repo}\scripts\installer\install-payload.sh"; Flags: dontcopy

[Icons]
Name: "{userprograms}\Hotend"; Filename: "{commonpf64}\WSL\wslg.exe"; \
  Parameters: "-d {#Distro} --cd ~ -- /opt/hotend/libexec/run hotend-desktop"; \
  IconFilename: "{app}\hotend.ico"; Comment: "Design and print with Hotend"

[Registry]
Root: HKCU; Subkey: "Software\Hotend"; ValueType: string; ValueName: "HandoffFolder"; \
  ValueData: "{code:HandoffFolder}"; Flags: uninsdeletekey

[Code]
const
  MarkerPath = '/etc/hotend/install.json';
  SlicerApp = '/opt/bambu-studio/AppRun';
  FirstStart = '/opt/hotend/libexec/first_start.py';
  Python = '/opt/hotend/lib/Hotend/python/bin/python';
  DRIVE_FIXED = 3;
  MaxWindowsPath = 240;

var
  DownloadsPage: TOutputMsgWizardPage;
  HandoffPage: TInputDirWizardPage;
  SlicerPage: TInputOptionWizardPage;
  WorkPage: TOutputProgressWizardPage;
  Updating: Boolean;
  SlicerInPlace: Boolean;
  StoredHandoff: String;
  LastLines: TArrayOfString;

function GetDriveType(Root: String): Cardinal;
  external 'GetDriveTypeW@kernel32.dll stdcall';

function Wsl(): String;
begin
  Result := ExpandConstant('{commonpf64}\WSL\wsl.exe');
end;

{ One argument of a Windows command line. The paths passed here hold no quotes (Windows
  forbids them in names); a trailing backslash is doubled so it does not escape the quote. }
function Arg(S: String): String;
begin
  if (Length(S) > 0) and (S[Length(S)] = '\') then
    S := S + '\';
  Result := '"' + S + '"';
end;

function HandoffFolder(Param: String): String;
begin
  if Updating then
    Result := StoredHandoff
  else
    Result := RemoveBackslashUnlessRoot(HandoffPage.Values[0]);
end;

{ /mnt/<drive>/... as Hotend mounts it, from a plain absolute Windows path. }
function LinuxPath(Windows: String): String;
begin
  Result := '/mnt/' + Lowercase(Copy(Windows, 1, 1)) + Copy(Windows, 3, MaxInt);
  StringChangeEx(Result, '\', '/', True);
end;

function DistroRegistered(): Boolean;
var
  Keys: TArrayOfString;
  I: Integer;
  Name: String;
begin
  Result := False;
  if RegGetSubkeyNames(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Lxss', Keys) then
    for I := 0 to GetArrayLength(Keys) - 1 do
      if RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Lxss\' + Keys[I],
        'DistributionName', Name) and (CompareText(Name, '{#Distro}') = 0) then
        Result := True;
end;

{ Runs a program inside the distribution as root, without a shell between (--exec), and
  shows its output on the work page: a line "progress <done> <total>" moves the bar, other
  lines become the detail; the last lines are kept for an error message. }
procedure OnOutput(const S: String; const Error, FirstLine: Boolean);
var
  Parts: TStringList;
  N: Integer;
begin
  Log(S);
  if Copy(S, 1, 9) = 'progress ' then
  begin
    Parts := TStringList.Create;
    try
      Parts.Delimiter := ' ';
      Parts.DelimitedText := S;
      if Parts.Count = 3 then
        WorkPage.SetProgress(StrToInt64Def(Parts[1], 0) div 1048576,
          StrToInt64Def(Parts[2], 1) div 1048576);
    finally
      Parts.Free;
    end;
    Exit;
  end;
  if Copy(S, 1, 6) = 'step: ' then
    WorkPage.SetText(WorkPage.Msg1Label.Caption, Copy(S, 7, MaxInt));
  N := GetArrayLength(LastLines);
  if N >= 8 then
  begin
    for N := 0 to 6 do
      LastLines[N] := LastLines[N + 1];
    LastLines[7] := S;
  end
  else
  begin
    SetArrayLength(LastLines, N + 1);
    LastLines[N] := S;
  end;
end;

function LastOutput(): String;
var
  I: Integer;
begin
  Result := '';
  for I := 0 to GetArrayLength(LastLines) - 1 do
    Result := Result + #13#10 + LastLines[I];
end;

function InDistro(Params, What: String; var Failure: String): Boolean;
var
  Code: Integer;
begin
  SetArrayLength(LastLines, 0);
  WorkPage.SetText(What, '');
  Log('wsl.exe ' + Params);
  Result := ExecAndLogOutput(Wsl(), '-d {#Distro} -u root --cd / --exec ' + Params, '',
    SW_HIDE, ewWaitUntilTerminated, Code, @OnOutput) and (Code = 0);
  if not Result then
    Failure := What + ' did not work (exit ' + IntToStr(Code) + ').' + LastOutput();
end;

function Plain(Params: String): Integer;
begin
  if not Exec(Wsl(), Params, '', SW_HIDE, ewWaitUntilTerminated, Result) then
    Result := -1;
end;

function HandoffProblem(Folder: String): String;
var
  I: Integer;
  Low: String;
begin
  Result := '';
  if (Length(Folder) < 4) or (Folder[2] <> ':') or (Folder[3] <> '\') then
    Result := 'Choose a folder on a drive letter, such as C:\Users\you\Hotend.'
  else if Length(Folder) > MaxWindowsPath then
    Result := 'Choose a folder whose path is at most 240 characters long.'
  else if GetDriveType(Copy(Folder, 1, 3)) <> DRIVE_FIXED then
    Result := 'Choose a folder on a fixed drive of this computer, not a network or removable drive.'
  else
  begin
    Low := Lowercase(Folder) + '\';
    if Copy(Low, 1, Length(GetWinDir()) + 1) = Lowercase(GetWinDir()) + '\' then
      Result := 'Choose a folder outside the Windows folder.';
    for I := 1 to Length(Folder) do
      if (Ord(Folder[I]) < 32) or (Pos(Folder[I], '<>"/|?*') > 0) or
        ((I > 2) and (Folder[I] = ':')) then
        Result := 'The folder''s path holds a character Windows does not allow in names.';
  end;
end;

function InitializeSetup(): Boolean;
begin
  Result := True;
  if not FileExists(Wsl()) or not FileExists(ExpandConstant('{commonpf64}\WSL\wslg.exe')) then
  begin
    MsgBox('Hotend runs in the Windows Subsystem for Linux (WSL), which is not installed on ' +
      'this computer, or is too old.' + #13#10#13#10 +
      'Install it from Microsoft (in a terminal: wsl --install --no-distribution, then ' +
      'restart Windows), and run this Setup again.', mbInformation, MB_OK);
    Result := False;
    Exit;
  end;
  Updating := DistroRegistered();
  if Updating then
  begin
    if Plain('-d {#Distro} -u root --cd / --exec test -f ' + MarkerPath) <> 0 then
    begin
      MsgBox('A WSL distribution named "{#Distro}" is on this computer, and this Setup did ' +
        'not make it. Setup leaves it alone and stops.', mbError, MB_OK);
      Result := False;
      Exit;
    end;
    if not RegQueryStringValue(HKCU, 'Software\Hotend', 'HandoffFolder', StoredHandoff) then
    begin
      MsgBox('Hotend is installed, but Setup cannot find which hand-off folder it uses. ' +
        'Uninstall Hotend and install it again.', mbError, MB_OK);
      Result := False;
      Exit;
    end;
    SlicerInPlace := Plain('-d {#Distro} -u root --cd / --exec test -x ' + SlicerApp) = 0;
  end;
end;

procedure InitializeWizard();
begin
  DownloadsPage := CreateOutputMsgPage(wpLicense, 'What Setup downloads',
    'Setup needs the internet; there is no offline installation.',
    'Setup asks WSL to install Ubuntu 24.04 (from Microsoft''s list of WSL distributions, ' +
    'made by Canonical) as a distribution named "{#Distro}", and installs the packages ' +
    'Hotend needs from Ubuntu''s archive. Each time Setup runs, Ubuntu''s packages in it ' +
    'are updated; they are not updated in between.' + #13#10#13#10 +
    'Bambu Studio {#SlicerVersion} for Linux (about {#SlicerMegabytes} MB) is downloaded ' +
    'from {#SlicerSource} only if you tick it on a later page.' + #13#10#13#10 +
    'Hotend itself is in this Setup. It runs with your rights on Windows; model code ' +
    'runs only in Hotend''s sandbox, which sees no Windows folder.');

  HandoffPage := CreateInputDirPage(DownloadsPage.ID, 'Hand-off folder',
    'Where should Hotend put the files you send to Bambu Connect?',
    'Hotend writes print files here and opens them in Bambu Connect or Explorer. ' +
    'Programs placed in this folder do not start from Hotend''s side.' + #13#10#13#10 +
    'To send prints, Hotend uses Bambu Connect: {#BambuConnectLink}',
    False, '');
  HandoffPage.Add('');
  HandoffPage.Values[0] := ExpandConstant('{userdocs}\Hotend');

  SlicerPage := CreateInputOptionPage(HandoffPage.ID, 'Slicer',
    'Download Bambu Studio for Hotend to slice with?',
    'Bambu Studio {#SlicerVersion} for Linux, about {#SlicerMegabytes} MB, from ' +
    '{#SlicerSource}. Licence: GNU Affero General Public License 3.0. Setup checks the ' +
    'download against the SHA-256 it expects, keeps nothing if it differs, and never ' +
    'downloads Bambu''s network plug-in.' + #13#10#13#10 +
    'Without it Hotend designs and checks models but cannot slice; run Setup again ' +
    'to download it later.',
    False, False);
  SlicerPage.Add('Download Bambu Studio {#SlicerVersion} (about {#SlicerMegabytes} MB)');
  SlicerPage.Values[0] := False;

  WorkPage := CreateOutputProgressPage('Installing Hotend', '');
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := (Updating and (PageID = HandoffPage.ID)) or
    (SlicerInPlace and (PageID = SlicerPage.ID));
end;

function NextButtonClick(CurPageID: Integer): Boolean;
var
  Problem: String;
begin
  Result := True;
  if CurPageID = HandoffPage.ID then
  begin
    Problem := HandoffProblem(RemoveBackslashUnlessRoot(HandoffPage.Values[0]));
    if Problem <> '' then
    begin
      MsgBox(Problem, mbError, MB_OK);
      Result := False;
    end;
  end;
end;

{ Everything that changes the distribution runs here, before Setup copies its own few
  files; a failure stops Setup with the reason and the last lines of output. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Handoff, Work, WorkLinux, Windows, Slicer, Mode, Failure: String;
begin
  Result := '';
  Handoff := HandoffFolder('');
  Windows := GetWinDir();
  Work := Handoff + '\.hotend-setup';
  WorkLinux := LinuxPath(Work);
  if SlicerPage.Values[0] and not SlicerInPlace then
    Slicer := 'fetch'
  else
    Slicer := 'skip';
  WorkPage.Show;
  try
    WorkPage.SetProgress(0, 0);
    if not ForceDirectories(Work) then
    begin
      Result := 'Setup cannot make the folder ' + Work + '.';
      Exit;
    end;
    WorkPage.SetText('Preparing Hotend''s files', '');
    ExtractTemporaryFile('hotend-payload.tar.gz');
    ExtractTemporaryFile('install-payload.sh');
    if not FileCopy(ExpandConstant('{tmp}\hotend-payload.tar.gz'), Work + '\hotend-payload.tar.gz', False) or
      not FileCopy(ExpandConstant('{tmp}\install-payload.sh'), Work + '\install-payload.sh', False) then
    begin
      Result := 'Setup cannot write to ' + Work + '.';
      Exit;
    end;

    { Kept from the start: a later run, even after a failure here, uses the same folder. }
    RegWriteStringValue(HKCU, 'Software\Hotend', 'HandoffFolder', Handoff);
    if Updating then
      Mode := '--update'
    else
    begin
      Mode := '--new';
      WorkPage.SetText('Installing Ubuntu 24.04 through WSL', 'This downloads Ubuntu from Microsoft''s list.');
      if Plain('--install Ubuntu-24.04 --name {#Distro} --location ' +
        Arg(ExpandConstant('{app}\distribution')) + ' --no-launch') <> 0 then
      begin
        Result := 'WSL could not install Ubuntu 24.04. Check the internet connection and run Setup again.';
        Exit;
      end;
    end;

    if not InDistro('/bin/bash ' + Arg(WorkLinux + '/install-payload.sh') + ' ' + Mode + ' ' +
      Arg(WorkLinux + '/hotend-payload.tar.gz') + ' {#PayloadSha256}',
      'Putting Hotend in place', Failure) then
    begin
      Result := Failure;
      Exit;
    end;
    DeleteFile(Work + '\hotend-payload.tar.gz');
    DeleteFile(Work + '\install-payload.sh');
    RemoveDir(Work);

    if not InDistro(Python + ' -I ' + FirstStart + ' configure --handoff ' + Arg(Handoff) +
      ' --windows ' + Arg(Windows), 'Updating Ubuntu''s packages and setting up Hotend',
      Failure) then
    begin
      Result := Failure;
      Exit;
    end;

    WorkPage.SetText('Restarting Hotend''s distribution', '');
    Plain('--terminate {#Distro}');

    if Slicer = 'fetch' then
      WorkPage.SetText('Downloading Bambu Studio {#SlicerVersion} (about {#SlicerMegabytes} MB)', '');
    if not InDistro(Python + ' -I ' + FirstStart + ' finish --handoff ' + Arg(Handoff) +
      ' --windows ' + Arg(Windows) + ' --payload-info /etc/hotend/pending-payload.json' +
      ' --slicer ' + Slicer, 'Finishing Hotend', Failure) then
    begin
      Result := Failure + #13#10#13#10 + 'Run Setup again to try once more.';
      Exit;
    end;
  finally
    DeleteFile(Work + '\hotend-payload.tar.gz');
    DeleteFile(Work + '\install-payload.sh');
    RemoveDir(Work);
    WorkPage.Hide;
  end;
end;

{ ---------------------------------------------------------------- uninstall }

function InitializeUninstall(): Boolean;
var
  Backup: String;
  Code: Integer;
begin
  Result := True;
  if not DistroRegistered() then
    Exit;
  if MsgBox('Also delete Hotend''s Linux distribution "{#Distro}", with all projects, ' +
    'settings and the slicer in it?' + #13#10#13#10 +
    'Choose No to keep it; only the Start menu entry is removed.',
    mbConfirmation, MB_YESNO or MB_DEFBUTTON2) <> IDYES then
    Exit;
  Backup := ExpandConstant('{userdocs}\Hotend-distribution-') +
    GetDateTimeString('yyyy-mm-dd', '-', ':') + '.tar';
  if MsgBox('Save a copy of the distribution first?' + #13#10#13#10 +
    'It is exported to ' + Backup + ' and can be brought back with wsl --import.',
    mbConfirmation, MB_YESNO) = IDYES then
  begin
    if not Exec(Wsl(), '--export {#Distro} ' + Arg(Backup), '', SW_HIDE,
      ewWaitUntilTerminated, Code) or (Code <> 0) then
    begin
      MsgBox('The copy could not be saved, so the distribution was not deleted. Uninstall ' +
        'stops here.', mbError, MB_OK);
      Result := False;
      Exit;
    end;
  end;
  if not Exec(Wsl(), '--unregister {#Distro}', '', SW_HIDE, ewWaitUntilTerminated, Code) or
    (Code <> 0) then
    MsgBox('WSL could not delete the distribution "{#Distro}"; it is still there.',
      mbError, MB_OK);
end;
