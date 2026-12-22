#ifndef MyAppVersion
  #define MyAppVersion "0.1.0"
#endif

[Setup]
AppId={{7B6F5E42-9C3D-4F8A-8D1E-42A1B6E9C305}
AppName=R15 Minitela
AppVersion={#MyAppVersion}
AppPublisher=Iorjunior
AppPublisherURL=https://github.com/Iorjunior/r15-minitela
AppSupportURL=https://github.com/Iorjunior/r15-minitela/issues
DefaultDirName={localappdata}\r15-minitela
DefaultGroupName=R15 Minitela
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
LicenseFile=..\LICENSE
OutputDir=output
OutputBaseFilename=r15-minitela-v{#MyAppVersion}-setup
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\r15-minitela.exe
UninstallDisplayName=R15 Minitela
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
AppMutex=Local\r15_minitela_tray
CloseApplications=yes
CloseApplicationsFilter=r15-minitela.exe

[Languages]
Name: "brazilianportuguese"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"

[Tasks]
Name: "autostart"; Description: "Iniciar automaticamente com o Windows"; GroupDescription: "Inicialização:"; Flags: checkedonce

[Files]
Source: "..\target\release\r15-minitela.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\R15 Minitela\R15 Minitela"; Filename: "{app}\r15-minitela.exe"
Name: "{autoprograms}\R15 Minitela\Desinstalar R15 Minitela"; Filename: "{uninstallexe}"

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "R15Minitela"; ValueData: """{app}\r15-minitela.exe"""; Flags: uninsdeletevalue; Tasks: autostart

[Run]
Filename: "{app}\r15-minitela.exe"; Description: "Iniciar o R15 Minitela na bandeja do sistema agora"; Flags: nowait postinstall skipifsilent

[Code]
procedure CloseRunningApp();
var
  Wnd: HWND;
  Attempts: Integer;
begin
  Wnd := FindWindowByClassName('r15_minitela_host');
  if Wnd <> 0 then
  begin
    { Send WM_CLOSE so the tray icon is removed cleanly without ghost icons }
    PostMessage(Wnd, $0010, 0, 0);
    Attempts := 0;
    while (Attempts < 25) and ((FindWindowByClassName('r15_minitela_host') <> 0) or CheckForMutexes('Local\r15_minitela_tray')) do
    begin
      Sleep(150);
      Attempts := Attempts + 1;
    end;
  end;
end;

function InitializeSetup(): Boolean;
begin
  CloseRunningApp();
  Result := True;
end;

function InitializeUninstall(): Boolean;
begin
  CloseRunningApp();
  Result := True;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
  begin
    { Clean up autostart entry even if it was enabled later from the tray menu }
    RegDeleteValue(HKEY_CURRENT_USER, 'Software\Microsoft\Windows\CurrentVersion\Run', 'R15Minitela');
  end;
end;
