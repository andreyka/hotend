; Hotend's Setup for Windows, built with Inno Setup 7.
;
; Build, after build-payload.sh, with the payload and its SHA-256 from it:
;   ISCC.exe /DVersion=<x.y.z> /DPayload=<hotend-payload-....tar.gz> /DPayloadSha256=<hex>
;            /DRepo=<checkout> /O<output folder> scripts\installer\hotend-setup.iss
;
; What it does, per person, without administrator rights:
;   1. refuses a WSL older than the first version that installs a distribution under a
;      name of its own (MinWsl), and a drive without room for the distribution;
;   2. says what it downloads and from whom (Ubuntu 24.04 through WSL, Ubuntu's packages,
;      and Bambu Studio); there is no offline install;
;   3. asks for the hand-off folder (where Hotend puts files for Bambu Connect and
;      Explorer; by default a Hotend folder in the person's profile folder, which cloud
;      drives do not synchronise) and whether to download Bambu Studio now (chosen by
;      default: Hotend needs it to slice);
;   4. on a first run has WSL install stock Ubuntu 24.04 as the distribution "Hotend"
;      without starting its own first-start questions, and records WSL's identifier of
;      it under Setup's registry key at once. A later run knows the distribution by that
;      identifier: without Hotend's marker inside it goes on as a first install (an
;      earlier run failed half-way), with the marker it updates in place. A distribution
;      named Hotend with another identifier, or with none recorded, is not Setup's and
;      is refused;
;   5. before it changes a distribution that exists, checks that Hotend is not running in
;      it (and asks the person to close Hotend if it is), then stops the distribution;
;   6. copies install-payload.sh and the payload into the hand-off folder's .hotend-setup
;      folder, and runs, as root inside the distribution and without a shell between:
;      install-payload.sh, first_start.py configure, restarts the distribution, then
;      first_start.py finish;
;   7. puts Hotend in the Start menu: WSL's windowless launcher for graphical programs
;      (wslg.exe) starts /opt/hotend/libexec/run hotend-desktop, so no console window
;      opens.
; Uninstall asks whether to delete the distribution with everything in it, and if so
; whether to save a copy first; it deletes only the distribution whose identifier Setup
; recorded, and keeps Setup's registry key as long as the distribution is kept.
;
; To verify at the first compile: WSL_UTF8=1 makes wsl.exe print UTF-8, which
; ExecAndLogOutput and ExecAndCaptureOutput then read as plain text.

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
; Only the archive that prove_payload.py sliced with becomes a Setup: its proof lies beside
; it, and the first line is the archive's SHA-256.
#define ProofFile Payload + ".proof"
#if !FileExists(ProofFile)
  #error This payload has no proof (<payload>.proof); build it with build-payload.sh
#endif
#if GetSHA256OfFile(Payload) != PayloadSha256
  #error The payload is not the file /DPayloadSha256 names
#endif
#define ProofHandle FileOpen(ProofFile)
#define ProvenSha256 FileRead(ProofHandle)
#expr FileClose(ProofHandle)
#if ProvenSha256 != PayloadSha256
  #error The proof beside this payload is for another archive
#endif

#define Distro "Hotend"
#define SetupKey "Software\Hotend"
#define SlicerVersion "02.09.01.70"
#define SlicerMegabytes "244"
; Defines are pasted into Pascal strings in [Code]: an apostrophe in one is written twice.
#define SlicerSource "Bambu Lab''s release page on GitHub (github.com/bambulab/BambuStudio)"
#define BambuConnectLink "https://wiki.bambulab.com/en/software/third-party-integration"
; The first WSL whose "wsl --install" takes --name and --location.
#define MinWsl "2.4.4"
; Measured: Ubuntu 24.04 with Hotend's packages, the payload unpacked twice during an
; update, Bambu Studio unpacked and its download, about 5.5 GB; with a margin:
#define NeedGigabytes "8"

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

[Run]
; The ticked box on the last page. The same start as the Start menu's; none in a silent run.
Filename: "{commonpf64}\WSL\wslg.exe"; Description: "Start Hotend now"; \
  Parameters: "-d {#Distro} --cd ~ -- /opt/hotend/libexec/run hotend-desktop"; \
  Flags: postinstall nowait skipifsilent

[Code]
const
  MarkerPath = '/etc/hotend/install.json';
  SlicerApp = '/opt/bambu-studio/AppRun';
  FirstStart = '/opt/hotend/libexec/first_start.py';
  Python = '/opt/hotend/lib/Hotend/python/bin/python';
  LxssKey = 'Software\Microsoft\Windows\CurrentVersion\Lxss';
  DRIVE_FIXED = 3;
  MaxWindowsPath = 240;

var
  DownloadsPage: TOutputMsgWizardPage;
  HandoffPage: TInputDirWizardPage;
  SlicerPage: TInputOptionWizardPage;
  WorkPage: TOutputProgressWizardPage;
  Registered: Boolean;   { a distribution named Hotend that Setup made is there }
  Updating: Boolean;     { ...and Hotend's marker is inside it }
  SlicerInPlace: Boolean;
  StoredHandoff: String;
  LastLines: TArrayOfString;

function GetDriveType(Root: String): Cardinal;
  external 'GetDriveTypeW@kernel32.dll stdcall';
function SetEnvironmentVariable(Name, Value: String): Boolean;
  external 'SetEnvironmentVariableW@kernel32.dll stdcall';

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

{ WSL's identifier of the distribution named Hotend, or '' if there is none. }
function HotendId(): String;
var
  Keys: TArrayOfString;
  I: Integer;
  Name: String;
begin
  Result := '';
  if RegGetSubkeyNames(HKCU, LxssKey, Keys) then
    for I := 0 to GetArrayLength(Keys) - 1 do
      if RegQueryStringValue(HKCU, LxssKey + '\' + Keys[I], 'DistributionName', Name) and
        (CompareText(Name, '{#Distro}') = 0) then
        Result := Keys[I];
end;

{ The Hotend distribution, if it is the one Setup made: its identifier matches the one
  Setup recorded when WSL installed it. }
function OurDistribution(): Boolean;
var
  Recorded: String;
begin
  Result := (HotendId() <> '') and
    RegQueryStringValue(HKCU, '{#SetupKey}', 'DistributionId', Recorded) and
    (CompareText(Recorded, HotendId()) = 0);
end;

{ Shows output on the work page: a line "progress <done> <total>" moves the bar, a line
  "step: ..." becomes the detail; the last lines are kept for an error message. }
procedure OnOutput(const S: String; const Error, FirstLine: Boolean);
var
  Parts: TStringList;
  N: Integer;
begin
  Log(S);
  { For the log only: where an unexpected error came from. }
  if Copy(S, 1, 5) = 'log: ' then
    Exit;
  if Copy(S, 1, 9) = 'progress ' then
  begin
    Parts := TStringList.Create;
    try
      Parts.Delimiter := ' ';
      Parts.DelimitedText := S;
      if (Parts.Count = 3) and (WorkPage <> nil) then
        WorkPage.SetProgress(StrToInt64Def(Parts[1], 0) div 1048576,
          StrToInt64Def(Parts[2], 1) div 1048576);
    finally
      Parts.Free;
    end;
    Exit;
  end;
  if (Copy(S, 1, 6) = 'step: ') and (WorkPage <> nil) then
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

{ wsl.exe itself, its messages kept for an error message. }
function WslLogged(Params: String; var Code: Integer): Boolean;
begin
  SetArrayLength(LastLines, 0);
  Log('wsl.exe ' + Params);
  Result := ExecAndLogOutput(Wsl(), Params, '', SW_HIDE, ewWaitUntilTerminated, Code,
    @OnOutput) and (Code = 0);
end;

{ A program inside the distribution as root, without a shell between (--exec). }
function InDistro(Params, What: String; var Failure: String): Boolean;
var
  Code: Integer;
begin
  WorkPage.SetText(What, '');
  Code := -1;
  Result := WslLogged('-d {#Distro} -u root --cd / --exec ' + Params, Code);
  if not Result then
    Failure := What + ' did not work (exit ' + IntToStr(Code) + ').' + LastOutput();
end;

function Plain(Params: String): Integer;
begin
  if not Exec(Wsl(), Params, '', SW_HIDE, ewWaitUntilTerminated, Result) then
    Result := -1;
end;

function Captured(Params: String): String;
var
  Code: Integer;
  Output: TExecOutput;
begin
  Result := '';
  if ExecAndCaptureOutput(Wsl(), Params, '', SW_HIDE, ewWaitUntilTerminated, Code,
    Output) and (Code = 0) and (GetArrayLength(Output.StdOut) > 0) then
    Result := Trim(Output.StdOut[0]);
end;

function DistroRunning(): Boolean;
var
  Code: Integer;
  Output: TExecOutput;
  I: Integer;
begin
  Result := False;
  if ExecAndCaptureOutput(Wsl(), '--list --running --quiet', '', SW_HIDE,
    ewWaitUntilTerminated, Code, Output) then
    for I := 0 to GetArrayLength(Output.StdOut) - 1 do
      if CompareText(Trim(Output.StdOut[I]), '{#Distro}') = 0 then
        Result := True;
end;

{ Hotend's window, command or a helper program running in the distribution. pgrep sees
  the first 15 characters of a name. }
function HotendRunning(): Boolean;
begin
  Result := DistroRunning() and (Plain('-d {#Distro} -u root --cd / --exec pgrep -x ' +
    '"hotend|hotend-desktop|hotend-sandbox|hotend-profile-|hotend-decode"') = 0);
end;

{ Before a distribution that exists is changed, exported or deleted: Hotend must not be
  running in it; then the distribution is stopped. False if the person gave up. }
function StopDistribution(): Boolean;
begin
  Result := True;
  while HotendRunning() do
    if MsgBox('Hotend is running. Close Hotend''s window and wait for its jobs to end, ' +
      'then choose Retry.', mbInformation, MB_RETRYCANCEL) <> IDRETRY then
    begin
      Result := False;
      Exit;
    end;
  Plain('--terminate {#Distro}');
end;

function WslVersionOk(): Boolean;
var
  Have: String;
  HaveVersion, Need: Int64;
begin
  Result := GetVersionNumbersString(Wsl(), Have) and
    StrToVersion(Have, HaveVersion) and StrToVersion('{#MinWsl}', Need) and
    (ComparePackedVersion(HaveVersion, Need) >= 0);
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
var
  Free, Total: Int64;
begin
  Result := False;
  SetEnvironmentVariable('WSL_UTF8', '1');
  if not FileExists(Wsl()) or not FileExists(ExpandConstant('{commonpf64}\WSL\wslg.exe')) then
  begin
    MsgBox('Hotend runs in the Windows Subsystem for Linux (WSL), which is not installed ' +
      'on this computer.' + #13#10#13#10 + 'Install it (in a terminal: wsl --install ' +
      '--no-distribution, then restart Windows), and run this Setup again.',
      mbInformation, MB_OK);
    Exit;
  end;
  if not WslVersionOk() then
  begin
    MsgBox('Hotend needs WSL {#MinWsl} or later, and the WSL on this computer is older.' + #13#10#13#10 +
      'Update it (in a terminal: wsl --update), and run this Setup again.',
      mbInformation, MB_OK);
    Exit;
  end;
  if (HotendId() <> '') and not OurDistribution() then
  begin
    MsgBox('A WSL distribution named "{#Distro}" is on this computer, and this Setup did ' +
      'not make it. Setup leaves it alone and stops.', mbError, MB_OK);
    Exit;
  end;
  Registered := OurDistribution();
  Updating := Registered and
    (Plain('-d {#Distro} -u root --cd / --exec test -f ' + MarkerPath) = 0);
  if Registered then
  begin
    if not RegQueryStringValue(HKCU, '{#SetupKey}', 'HandoffFolder', StoredHandoff) then
      StoredHandoff := Captured('-d {#Distro} -u root --cd / --exec ' + Python +
        ' -I -c "import json; print(json.load(open(''' + MarkerPath + '''))[''handoff''])"');
    if Updating and (StoredHandoff = '') then
    begin
      MsgBox('Hotend is installed, but Setup cannot find which hand-off folder it uses.',
        mbError, MB_OK);
      Exit;
    end;
    SlicerInPlace := Updating and
      (Plain('-d {#Distro} -u root --cd / --exec test -x ' + SlicerApp) = 0);
  end;
  if not Registered then
    if not GetSpaceOnDisk64(ExtractFileDrive(ExpandConstant('{localappdata}')), Free, Total) or
      (Free div 1073741824 < {#NeedGigabytes}) then
    begin
      MsgBox('Hotend needs about {#NeedGigabytes} GB free on drive ' +
        ExtractFileDrive(ExpandConstant('{localappdata}')) + ' for its Linux distribution. ' +
        'Make room there and run this Setup again.', mbInformation, MB_OK);
      Exit;
    end;
  Result := True;
end;

procedure InitializeWizard();
begin
  DownloadsPage := CreateOutputMsgPage(wpLicense, 'What Setup downloads',
    'Setup needs the internet; there is no offline installation.',
    'Setup asks WSL to install Ubuntu 24.04 (from Microsoft''s list of WSL distributions, ' +
    'made by Canonical) as a distribution named "{#Distro}", and installs the packages ' +
    'Hotend needs from Ubuntu''s archive. Each time Setup runs, Ubuntu''s packages in it ' +
    'are updated; they are not updated in between.' + #13#10#13#10 +
    'Bambu Studio {#SlicerVersion} for Linux (about {#SlicerMegabytes} MB), which Hotend ' +
    'slices with, comes from {#SlicerSource}; a later page asks about it.' + #13#10#13#10 +
    'Hotend itself is in this Setup. It runs with your rights on Windows; model code ' +
    'runs only in Hotend''s sandbox, which sees no Windows folder.');

  HandoffPage := CreateInputDirPage(DownloadsPage.ID, 'Hand-off folder',
    'Where should Hotend put the files you send to Bambu Connect?',
    'Hotend writes print files here and opens them in Bambu Connect or Explorer. ' +
    'Programs placed in this folder do not start from Hotend''s side. A folder that a ' +
    'cloud drive synchronises would upload every print file.' + #13#10#13#10 +
    'To send prints, Hotend uses Bambu Connect: {#BambuConnectLink}',
    False, '');
  HandoffPage.Add('');
  if StoredHandoff <> '' then
    HandoffPage.Values[0] := StoredHandoff
  else
    HandoffPage.Values[0] := ExpandConstant('{%USERPROFILE}\Hotend');

  SlicerPage := CreateInputOptionPage(HandoffPage.ID, 'Bambu Studio',
    'Hotend needs its own Bambu Studio to slice.',
    'Hotend runs in its own Linux system and cannot use the Bambu Studio you may ' +
    'have in Windows. That one is not touched, and you can go on using it.' + #13#10#13#10 +
    'Bambu Studio {#SlicerVersion} for Linux, about {#SlicerMegabytes} MB, from ' +
    '{#SlicerSource}. Licence: GNU Affero General Public License 3.0. Setup checks the ' +
    'download against the SHA-256 it expects, keeps nothing if it differs, and never ' +
    'downloads Bambu''s network plug-in.',
    True, False);
  SlicerPage.Add('Download Bambu Studio now (needed for slicing)');
  SlicerPage.Add('Not now: Hotend cannot slice until you run Setup again and choose ' +
    'the download');
  SlicerPage.SelectedValueIndex := 0;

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
  Code: Integer;
begin
  Result := '';
  Handoff := HandoffFolder('');
  Windows := GetWinDir();
  Work := Handoff + '\.hotend-setup';
  WorkLinux := LinuxPath(Work);
  if (SlicerPage.SelectedValueIndex = 0) and not SlicerInPlace then
    Slicer := 'fetch'
  else
    Slicer := 'skip';
  if Registered and not StopDistribution() then
  begin
    Result := 'Hotend is still running, so Setup changed nothing. Run Setup again after ' +
      'closing it.';
    Exit;
  end;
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
    if not CopyFile(ExpandConstant('{tmp}\hotend-payload.tar.gz'), Work + '\hotend-payload.tar.gz', False) or
      not CopyFile(ExpandConstant('{tmp}\install-payload.sh'), Work + '\install-payload.sh', False) then
    begin
      Result := 'Setup cannot write to ' + Work + '.';
      Exit;
    end;

    { Kept from the start: a later run, even after a failure here, uses the same folder. }
    RegWriteStringValue(HKCU, '{#SetupKey}', 'HandoffFolder', Handoff);
    if Updating then
      Mode := '--update'
    else
    begin
      Mode := '--new';
      if not Registered then
      begin
        WorkPage.SetText('Adding a separate Linux system for Hotend',
          'WSL downloads Ubuntu 24.04. Your other Linux systems are not changed.');
        Code := -1;
        if not WslLogged('--install Ubuntu-24.04 --name {#Distro} --location ' +
          Arg(ExpandConstant('{app}\distribution')) + ' --no-launch', Code) then
        begin
          Result := 'WSL could not install Ubuntu 24.04 (exit ' + IntToStr(Code) +
            '). WSL said:' + LastOutput();
          Exit;
        end;
        { Recorded at once: from now on this distribution is known as Setup's own. }
        if HotendId() = '' then
        begin
          Result := 'WSL reported success but lists no distribution named "{#Distro}".';
          Exit;
        end;
        RegWriteStringValue(HKCU, '{#SetupKey}', 'DistributionId', HotendId());
        Registered := True;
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
      Result := Failure + #13#10#13#10 + 'Run Setup again to try once more. If it stops ' +
        'here again, report it with Setup''s log: ' + ExpandConstant('{log}');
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
  Code, Answer: Integer;
begin
  Result := True;
  SetEnvironmentVariable('WSL_UTF8', '1');
  { Only the distribution Setup made; Setup's key stays while the distribution does. }
  if not OurDistribution() then
    Exit;
  if MsgBox('Also delete Hotend''s Linux distribution "{#Distro}", with all projects, ' +
    'settings and pictures in it?' + #13#10#13#10 +
    'Choose No to keep it; only the Start menu entry is removed, and installing Hotend ' +
    'again finds it.', mbConfirmation, MB_YESNO or MB_DEFBUTTON2) <> IDYES then
    Exit;
  Backup := ExpandConstant('{%USERPROFILE}\Hotend-distribution-') +
    GetDateTimeString('yyyy-mm-dd', '-', ':') + '.tar';
  Answer := TaskDialogMsgBox('Save a copy of the distribution first?',
    'A copy is saved to ' + Backup + ' and can be brought back with wsl --import.',
    mbConfirmation, MB_YESNOCANCEL, ['Save a copy, then delete', 'Delete without a copy'], 0);
  if Answer = IDCANCEL then
  begin
    Result := False;
    Exit;
  end;
  if (Answer = IDNO) and (MsgBox('Delete without a copy? All projects, settings and ' +
    'pictures in Hotend''s distribution are then gone for good.', mbConfirmation,
    MB_YESNO or MB_DEFBUTTON2) <> IDYES) then
  begin
    Result := False;
    Exit;
  end;
  if not StopDistribution() then
  begin
    Result := False;
    Exit;
  end;
  if Answer = IDYES then
    if not Exec(Wsl(), '--export {#Distro} ' + Arg(Backup), '', SW_HIDE,
      ewWaitUntilTerminated, Code) or (Code <> 0) then
    begin
      MsgBox('The copy could not be saved, so the distribution was not deleted. Uninstall ' +
        'stops here.', mbError, MB_OK);
      Result := False;
      Exit;
    end;
  if Exec(Wsl(), '--unregister {#Distro}', '', SW_HIDE, ewWaitUntilTerminated, Code) and
    (Code = 0) then
    RegDeleteKeyIncludingSubkeys(HKCU, '{#SetupKey}')
  else
    MsgBox('WSL could not delete the distribution "{#Distro}"; it is still there, and ' +
      'installing Hotend again finds it.', mbError, MB_OK);
end;
