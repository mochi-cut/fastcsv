; Inno Setup 6 installer script for fastcsv
; Build from repo root:
;   iscc /DAppVersion=0.1.0 /DAppArch=x64 /DBinaryPath=..\..\target\dist\fastcsv.exe packaging\windows\fastcsv.iss

#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif

#ifndef AppArch
  #define AppArch "x64"
#endif

#if AppArch == "arm64" || AppArch == "aarch64"
  #define InnoArch "arm64"
#elif AppArch == "x64" || AppArch == "x86_64"
  #define InnoArch "x64compatible"
#else
  #error "Unsupported AppArch: expected x64 or arm64"
#endif

#ifndef BinaryPath
  #define BinaryPath "..\..\target\dist\fastcsv.exe"
#endif

#define AppName "fastcsv"
#define AppDirName "fastcsv"
#define AppExeName "fastcsv.exe"
#define AppPublisher "mochi-cut"
#define AppURL "https://github.com/mochi-cut/fastcsv"
#define AppProgId "fastcsv.Document"

[Setup]
AppId={{8C6F2E94-6D3B-4B7A-9F5E-1A4E7B2C3D81}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppURL}
AppSupportURL={#AppURL}/issues
AppUpdatesURL={#AppURL}/releases
DefaultDirName={autopf}\{#AppDirName}
DefaultGroupName={#AppName}
AllowNoIcons=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog commandline
ArchitecturesAllowed={#InnoArch}
ArchitecturesInstallIn64BitMode={#InnoArch}
SetupIconFile=..\..\assets\icons\fastcsv.ico
UninstallDisplayIcon={app}\{#AppExeName}
UninstallDisplayName={#AppName}
OutputDir=..\..\target\installer
OutputBaseFilename=fastcsv-{#AppVersion}-{#AppArch}-windows-setup
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
LanguageDetectionMethod=uilanguage
ShowLanguageDialog=auto
ChangesAssociations=yes
ChangesEnvironment=yes
CloseApplications=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "japanese"; MessagesFile: "compiler:Languages\Japanese.isl"

[CustomMessages]
english.TaskGroupIntegration=Desktop & CLI integration:
english.TaskDesktopIcon=Create a &desktop shortcut
english.TaskAddToPath=Add fastcsv to &PATH (enables `fastcsv` from terminal)
english.TaskContextMenu=Add "Open with fastcsv" to Explorer context menu (.csv, .tsv, .tab)
english.TaskAssociateCsv=Set fastcsv as the default application for .csv, .tsv, and .tab files
english.OpenWithFastcsv=Open with fastcsv
english.DocTypeName=CSV / TSV Document
english.LaunchApp=Launch fastcsv

japanese.TaskGroupIntegration=デスクトップ・CLI 連携:
japanese.TaskDesktopIcon=デスクトップにショートカットを作成する(&D)
japanese.TaskAddToPath=PATH に fastcsv を追加する（ターミナルから `fastcsv` を起動可能）(&P)
japanese.TaskContextMenu=エクスプローラーの右クリックメニューに「fastcsv で開く」を追加する (.csv, .tsv, .tab)
japanese.TaskAssociateCsv=.csv / .tsv / .tab ファイルの既定のアプリに設定する
japanese.OpenWithFastcsv=fastcsv で開く
japanese.DocTypeName=CSV / TSV ドキュメント
japanese.LaunchApp=fastcsv を起動する

[Tasks]
Name: "addtopath"; Description: "{cm:TaskAddToPath}"; GroupDescription: "{cm:TaskGroupIntegration}"
Name: "desktopicon"; Description: "{cm:TaskDesktopIcon}"; GroupDescription: "{cm:TaskGroupIntegration}"; Flags: unchecked
Name: "contextmenu"; Description: "{cm:TaskContextMenu}"; GroupDescription: "{cm:TaskGroupIntegration}"; Flags: unchecked
Name: "associatecsv"; Description: "{cm:TaskAssociateCsv}"; GroupDescription: "{cm:TaskGroupIntegration}"; Flags: unchecked

[Files]
Source: "{#BinaryPath}"; DestDir: "{app}"; DestName: "{#AppExeName}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExeName}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; Tasks: desktopicon

[InstallDelete]
; Shortcuts left by v0.1.x, which named the app "Fast CSV".
Type: files; Name: "{autoprograms}\Fast CSV.lnk"
Type: files; Name: "{autodesktop}\Fast CSV.lnk"

[Registry]
; App Paths registration (enables launching via Win+R -> fastcsv)
Root: HKA; Subkey: "Software\Microsoft\Windows\CurrentVersion\App Paths\{#AppExeName}"; ValueType: string; ValueName: ""; ValueData: "{app}\{#AppExeName}"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Microsoft\Windows\CurrentVersion\App Paths\{#AppExeName}"; ValueType: string; ValueName: "Path"; ValueData: "{app}"

; Non-intrusive "Open with" registration (always installed; does not hijack Excel)
Root: HKA; Subkey: "Software\Classes\Applications\{#AppExeName}"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "{#AppName}"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\Applications\{#AppExeName}\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExeName}"",0"
Root: HKA; Subkey: "Software\Classes\Applications\{#AppExeName}\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExeName}"" --reuse-window ""%1"""
Root: HKA; Subkey: "Software\Classes\Applications\{#AppExeName}\SupportedTypes"; ValueType: string; ValueName: ".csv"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\{#AppExeName}\SupportedTypes"; ValueType: string; ValueName: ".tsv"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\{#AppExeName}\SupportedTypes"; ValueType: string; ValueName: ".tab"; ValueData: ""

; ProgID + OpenWithProgids for Windows "Default apps" and "Open with"
Root: HKA; Subkey: "Software\Classes\{#AppProgId}"; ValueType: string; ValueName: ""; ValueData: "{cm:DocTypeName}"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\{#AppProgId}\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExeName}"",0"
Root: HKA; Subkey: "Software\Classes\{#AppProgId}\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExeName}"" --reuse-window ""%1"""
Root: HKA; Subkey: "Software\Classes\.csv\OpenWithProgids"; ValueType: string; ValueName: "{#AppProgId}"; ValueData: ""; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\.tsv\OpenWithProgids"; ValueType: string; ValueName: "{#AppProgId}"; ValueData: ""; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\.tab\OpenWithProgids"; ValueType: string; ValueName: "{#AppProgId}"; ValueData: ""; Flags: uninsdeletevalue

; Optional Explorer context menu ("Open with fastcsv")
Root: HKA; Subkey: "Software\Classes\SystemFileAssociations\.csv\shell\fastcsv"; ValueType: string; ValueName: ""; ValueData: "{cm:OpenWithFastcsv}"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\SystemFileAssociations\.csv\shell\fastcsv"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#AppExeName}"",0"; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\SystemFileAssociations\.csv\shell\fastcsv\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExeName}"" --reuse-window ""%1"""; Tasks: contextmenu

Root: HKA; Subkey: "Software\Classes\SystemFileAssociations\.tsv\shell\fastcsv"; ValueType: string; ValueName: ""; ValueData: "{cm:OpenWithFastcsv}"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\SystemFileAssociations\.tsv\shell\fastcsv"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#AppExeName}"",0"; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\SystemFileAssociations\.tsv\shell\fastcsv\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExeName}"" --reuse-window ""%1"""; Tasks: contextmenu

Root: HKA; Subkey: "Software\Classes\SystemFileAssociations\.tab\shell\fastcsv"; ValueType: string; ValueName: ""; ValueData: "{cm:OpenWithFastcsv}"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\SystemFileAssociations\.tab\shell\fastcsv"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#AppExeName}"",0"; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\SystemFileAssociations\.tab\shell\fastcsv\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExeName}"" --reuse-window ""%1"""; Tasks: contextmenu

; Optional default file association
Root: HKA; Subkey: "Software\Classes\.csv"; ValueType: string; ValueName: ""; ValueData: "{#AppProgId}"; Flags: uninsdeletevalue; Tasks: associatecsv
Root: HKA; Subkey: "Software\Classes\.tsv"; ValueType: string; ValueName: ""; ValueData: "{#AppProgId}"; Flags: uninsdeletevalue; Tasks: associatecsv
Root: HKA; Subkey: "Software\Classes\.tab"; ValueType: string; ValueName: ""; ValueData: "{#AppProgId}"; Flags: uninsdeletevalue; Tasks: associatecsv

[Run]
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchApp}"; Flags: nowait postinstall skipifsilent

[Code]
procedure GetEnvLocation(var RootKey: Integer; var SubKey: String);
begin
  if IsAdminInstallMode then
  begin
    RootKey := HKEY_LOCAL_MACHINE;
    SubKey := 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment';
  end
  else
  begin
    RootKey := HKEY_CURRENT_USER;
    SubKey := 'Environment';
  end;
end;

function NormalizePathEntry(const S: String): String;
begin
  Result := Lowercase(Trim(S));
  while (Length(Result) > 1) and (Result[Length(Result)] = '\') do
    Delete(Result, Length(Result), 1);
end;

procedure AddDirToPath(const DirPath: String);
var
  RootKey: Integer;
  SubKey, CurrentPath, Rest, Entry, TargetNorm, NewPath: String;
  SepPos: Integer;
  Found: Boolean;
begin
  GetEnvLocation(RootKey, SubKey);
  CurrentPath := '';
  RegQueryStringValue(RootKey, SubKey, 'Path', CurrentPath);

  TargetNorm := NormalizePathEntry(DirPath);
  Found := False;
  Rest := CurrentPath;
  while Length(Rest) > 0 do
  begin
    SepPos := Pos(';', Rest);
    if SepPos > 0 then
    begin
      Entry := Copy(Rest, 1, SepPos - 1);
      Delete(Rest, 1, SepPos);
    end
    else
    begin
      Entry := Rest;
      Rest := '';
    end;
    if NormalizePathEntry(Entry) = TargetNorm then
    begin
      Found := True;
      Break;
    end;
  end;

  if Found then
    Exit;

  NewPath := CurrentPath;
  if (Length(NewPath) > 0) and (NewPath[Length(NewPath)] <> ';') then
    NewPath := NewPath + ';';
  NewPath := NewPath + DirPath;

  RegWriteExpandStringValue(RootKey, SubKey, 'Path', NewPath);
end;

procedure RemoveDirFromPath(const DirPath: String);
var
  RootKey: Integer;
  SubKey, CurrentPath, Rest, Entry, TargetNorm, NewPath: String;
  SepPos: Integer;
  Changed: Boolean;
begin
  GetEnvLocation(RootKey, SubKey);
  if not RegQueryStringValue(RootKey, SubKey, 'Path', CurrentPath) then
    Exit;

  TargetNorm := NormalizePathEntry(DirPath);
  NewPath := '';
  Changed := False;
  Rest := CurrentPath;

  while Length(Rest) > 0 do
  begin
    SepPos := Pos(';', Rest);
    if SepPos > 0 then
    begin
      Entry := Copy(Rest, 1, SepPos - 1);
      Delete(Rest, 1, SepPos);
    end
    else
    begin
      Entry := Rest;
      Rest := '';
    end;

    if NormalizePathEntry(Entry) = TargetNorm then
    begin
      Changed := True;
    end
    else if Length(Trim(Entry)) > 0 then
    begin
      if Length(NewPath) > 0 then
        NewPath := NewPath + ';';
      NewPath := NewPath + Entry;
    end;
  end;

  if Changed then
    RegWriteExpandStringValue(RootKey, SubKey, 'Path', NewPath);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('addtopath') then
    AddDirToPath(ExpandConstant('{app}'));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    RemoveDirFromPath(ExpandConstant('{app}'));
end;
