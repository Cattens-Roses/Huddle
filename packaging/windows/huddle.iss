#define AppName "Huddle"
#define AppPublisher "Huddle"
#define AppExeName "Huddle.exe"
#define AppVersion GetEnv("HUDDLE_VERSION")
#define SourceExe GetEnv("HUDDLE_EXE")
#define OutputDir GetEnv("HUDDLE_DIST")
#define SetupName "Huddle-Setup"

[Setup]
AppId={{A7C3E1B2-4F58-4D1A-9C6E-2B8F0A1D7E44}
AppName={#AppName}
ChangesAssociations=yes
AppVersion={#AppVersion}
AppPublisher={#AppPublisher}
; Per-user install so the folder stays writable for in-app differential updates.
DefaultDirName={localappdata}\Programs\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
UninstallDisplayIcon={app}\{#AppExeName},0
SetupIconFile=..\..\assets\windows\huddle.ico
OutputDir={#OutputDir}
OutputBaseFilename={#SetupName}
Compression=lzma2
SolidCompression=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=commandline dialog
WizardStyle=modern
WizardImageFile=..\..\assets\windows\wizard.bmp
WizardSmallImageFile=..\..\assets\windows\wizard-small.bmp
WizardImageStretch=yes

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Additional shortcuts:"

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "{#AppExeName}"; Flags: ignoreversion
Source: "..\..\COPYING"; DestDir: "{app}"; DestName: "LICENSE"; Flags: ignoreversion
Source: "..\..\THIRD-PARTY.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExeName}"; IconFilename: "{app}\{#AppExeName}"; IconIndex: 0; AppUserModelID: "app.huddle.desktop"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; IconFilename: "{app}\{#AppExeName}"; IconIndex: 0; AppUserModelID: "app.huddle.desktop"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Classes\Huddle.Matrix"; ValueType: string; ValueData: "URL:Matrix"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\Huddle.Matrix"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\Huddle.Matrix\DefaultIcon"; ValueType: string; ValueData: "{app}\{#AppExeName},0"
Root: HKCU; Subkey: "Software\Classes\Huddle.Matrix\shell\open\command"; ValueType: string; ValueData: """{app}\{#AppExeName}"" ""%1"""
Root: HKCU; Subkey: "Software\Huddle\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "Huddle"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Huddle\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "Matrix chat client"
Root: HKCU; Subkey: "Software\Huddle\Capabilities\URLAssociations"; ValueType: string; ValueName: "matrix"; ValueData: "Huddle.Matrix"
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "Huddle"; ValueData: "Software\Huddle\Capabilities"; Flags: uninsdeletevalue
; The app adds this itself when "Start on login" is on; only clean it up.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "Huddle"; Flags: uninsdeletevalue dontcreatekey
; Supply a default only when another Matrix client has not registered one.
Root: HKCU; Subkey: "Software\Classes\matrix"; ValueType: string; ValueData: "URL:Matrix"; Check: CanRegisterMatrix
Root: HKCU; Subkey: "Software\Classes\matrix"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""; Check: CanRegisterMatrix
Root: HKCU; Subkey: "Software\Classes\matrix\DefaultIcon"; ValueType: string; ValueData: "{app}\{#AppExeName},0"; Check: CanRegisterMatrix
Root: HKCU; Subkey: "Software\Classes\matrix\shell\open\command"; ValueType: string; ValueData: """{app}\{#AppExeName}"" ""%1"""; Check: CanRegisterMatrix

[Code]
function CanRegisterMatrix: Boolean;
var Command: String;
begin
  Result := not RegQueryStringValue(HKCR, 'matrix\shell\open\command', '', Command)
    or (CompareText(Command, ExpandConstant('"{app}\{#AppExeName}" "%1"')) = 0);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var Command: String;
begin
  if CurUninstallStep = usPostUninstall then
    if RegQueryStringValue(HKCU, 'Software\Classes\matrix\shell\open\command', '', Command) then
      if CompareText(Command, ExpandConstant('"{app}\{#AppExeName}" "%1"')) = 0 then
        RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Classes\matrix');
end;
