; Zim Input Method Inno Setup script (0.1.0)
; Build with scripts\build-installer.ps1 (it passes MyAppVersion/SourceDir/OutputDir).

#ifndef MyAppVersion
  #define MyAppVersion "0.1.0"
#endif
#ifndef SourceDir
  #define SourceDir "..\dist\stage"
#endif
#ifndef OutputDir
  #define OutputDir "..\dist"
#endif

#define ZimClsid "{{B5C3E2D1-7A4F-4E6B-9D2C-1F8A3B6C9D0E}"
#define ZimProfileGuid "{{C4D5E6F7-8A9B-4C1D-A2E3-F4B5C6D7E8F9}"
#define ZimKeyboardCategory "{{34745C63-B2F0-4784-8B67-5E12C8701A31}"
#define ZimLangKey "0x00000804"
; build-installer.ps1 passes the actual content-hash filenames via /D.
#ifndef ZimTsfName
  #define ZimTsfName "zim_tsf_" + MyAppVersion + ".dll"
#endif
#ifndef ZimTsf32Name
  #define ZimTsf32Name "zim_tsf32_" + MyAppVersion + ".dll"
#endif

[Setup]
AppId={{7E61B30A-4A0E-4F3E-9B5D-2A9D1C6E8A10}
AppName=Zim 输入法
AppVersion={#MyAppVersion}
AppVerName=Zim 输入法 {#MyAppVersion}
AppPublisher=Zim
DefaultDirName={localappdata}\zim
DefaultGroupName=Zim 输入法
DisableDirPage=yes
DisableProgramGroupPage=yes
OutputDir={#OutputDir}
OutputBaseFilename=Zim-Setup-{#MyAppVersion}
SetupIconFile=..\assets\icons\zim.ico
UninstallDisplayIcon={app}\zim-desktop.exe
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
VersionInfoVersion={#MyAppVersion}.0
VersionInfoProductVersion={#MyAppVersion}
VersionInfoTextVersion={#MyAppVersion}
VersionInfoProductName=Zim 输入法
VersionInfoDescription=Zim 输入法安装程序
VersionInfoCompany=Zim
InfoBeforeFile=before-install.txt
; Never use Restart Manager to close every process that has a TSF DLL loaded
; (Explorer, browsers, chat apps, editors...). The TSF DLL names are content
; hashed and installed with onlyifdoesntexist, so running hosts keep their old
; mapped file and new activations pick up the new DLL via the registry.
CloseApplications=no
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Files]
Source: "{#SourceDir}\zim-desktop.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\zim-voice.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\zim-ime.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\sherpa-onnx-c-api.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\onnxruntime.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\tsf\{#ZimTsfName}"; DestDir: "{app}\tsf"; Flags: onlyifdoesntexist
Source: "{#SourceDir}\tsf\{#ZimTsf32Name}"; DestDir: "{app}\tsf"; Flags: onlyifdoesntexist
Source: "{#SourceDir}\models\sensevoice\model.int8.onnx"; DestDir: "{userappdata}\zim\models\sensevoice"; Flags: ignoreversion
Source: "{#SourceDir}\models\sensevoice\tokens.txt"; DestDir: "{userappdata}\zim\models\sensevoice"; Flags: ignoreversion
Source: "{#SourceDir}\setup\register-tsf.ps1"; DestDir: "{app}\setup"; Flags: ignoreversion
Source: "{#SourceDir}\setup\unregister-tsf.ps1"; DestDir: "{app}\setup"; Flags: ignoreversion

[Icons]
Name: "{group}\Zim 输入法设置"; Filename: "{app}\zim-desktop.exe"; WorkingDir: "{app}"; Comment: "Zim 输入法设置与试打"
Name: "{group}\卸载 Zim 输入法"; Filename: "{uninstallexe}"

[Registry]
; COM in-proc server (x64)
Root: HKLM; Subkey: "SOFTWARE\Classes\CLSID\{#ZimClsid}"; ValueType: string; ValueName: ""; ValueData: "Zim 输入法"; Flags: uninsdeletekey
Root: HKLM; Subkey: "SOFTWARE\Classes\CLSID\{#ZimClsid}\InprocServer32"; ValueType: string; ValueName: ""; ValueData: "{app}\tsf\{#ZimTsfName}"; Flags: uninsdeletekey
Root: HKLM; Subkey: "SOFTWARE\Classes\CLSID\{#ZimClsid}\InprocServer32"; ValueType: string; ValueName: "ThreadingModel"; ValueData: "Apartment"
Root: HKCU; Subkey: "Software\Classes\CLSID\{#ZimClsid}"; ValueType: string; ValueName: ""; ValueData: "Zim 输入法"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\CLSID\{#ZimClsid}\InprocServer32"; ValueType: string; ValueName: ""; ValueData: "{app}\tsf\{#ZimTsfName}"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\CLSID\{#ZimClsid}\InprocServer32"; ValueType: string; ValueName: "ThreadingModel"; ValueData: "Apartment"

; COM in-proc server (x86 / WOW6432Node)
Root: HKLM; Subkey: "SOFTWARE\WOW6432Node\Classes\CLSID\{#ZimClsid}"; ValueType: string; ValueName: ""; ValueData: "Zim 输入法"; Flags: uninsdeletekey
Root: HKLM; Subkey: "SOFTWARE\WOW6432Node\Classes\CLSID\{#ZimClsid}\InprocServer32"; ValueType: string; ValueName: ""; ValueData: "{app}\tsf\{#ZimTsf32Name}"; Flags: uninsdeletekey
Root: HKLM; Subkey: "SOFTWARE\WOW6432Node\Classes\CLSID\{#ZimClsid}\InprocServer32"; ValueType: string; ValueName: "ThreadingModel"; ValueData: "Apartment"
Root: HKCU; Subkey: "Software\Classes\WOW6432Node\CLSID\{#ZimClsid}"; ValueType: string; ValueName: ""; ValueData: "Zim 输入法"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\WOW6432Node\CLSID\{#ZimClsid}\InprocServer32"; ValueType: string; ValueName: ""; ValueData: "{app}\tsf\{#ZimTsf32Name}"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\WOW6432Node\CLSID\{#ZimClsid}\InprocServer32"; ValueType: string; ValueName: "ThreadingModel"; ValueData: "Apartment"

; TSF TIP and language profile (x64)
Root: HKLM; Subkey: "SOFTWARE\Microsoft\CTF\TIP\{#ZimClsid}"; ValueType: string; ValueName: ""; ValueData: "Zim 输入法"; Flags: uninsdeletekey
Root: HKLM; Subkey: "SOFTWARE\Microsoft\CTF\TIP\{#ZimClsid}\LanguageProfile\{#ZimLangKey}\{#ZimProfileGuid}"; ValueType: string; ValueName: "Description"; ValueData: "Zim 输入法"
Root: HKLM; Subkey: "SOFTWARE\Microsoft\CTF\TIP\{#ZimClsid}\LanguageProfile\{#ZimLangKey}\{#ZimProfileGuid}"; ValueType: string; ValueName: "IconFile"; ValueData: "{app}\tsf\{#ZimTsfName}"
Root: HKLM; Subkey: "SOFTWARE\Microsoft\CTF\TIP\{#ZimClsid}\LanguageProfile\{#ZimLangKey}\{#ZimProfileGuid}"; ValueType: dword; ValueName: "IconIndex"; ValueData: "0"
Root: HKLM; Subkey: "SOFTWARE\Microsoft\CTF\TIP\{#ZimClsid}\LanguageProfile\{#ZimLangKey}\{#ZimProfileGuid}"; ValueType: dword; ValueName: "Enable"; ValueData: "1"
Root: HKLM; Subkey: "SOFTWARE\Microsoft\CTF\TIP\{#ZimClsid}\Category\Category\{#ZimKeyboardCategory}\{#ZimClsid}"; ValueType: string; ValueName: ""; ValueData: ""
Root: HKLM; Subkey: "SOFTWARE\Microsoft\CTF\TIP\{#ZimClsid}\Category\Item\{#ZimClsid}"; ValueType: string; ValueName: ""; ValueData: "Zim 输入法"
Root: HKLM; Subkey: "SOFTWARE\Microsoft\CTF\TIP\{#ZimClsid}\Category\Item\{#ZimClsid}\{#ZimKeyboardCategory}"; ValueType: string; ValueName: ""; ValueData: ""

; TSF TIP and language profile (x86 / WOW6432Node)
Root: HKLM; Subkey: "SOFTWARE\WOW6432Node\Microsoft\CTF\TIP\{#ZimClsid}"; ValueType: string; ValueName: ""; ValueData: "Zim 输入法"; Flags: uninsdeletekey
Root: HKLM; Subkey: "SOFTWARE\WOW6432Node\Microsoft\CTF\TIP\{#ZimClsid}\LanguageProfile\{#ZimLangKey}\{#ZimProfileGuid}"; ValueType: string; ValueName: "Description"; ValueData: "Zim 输入法"
Root: HKLM; Subkey: "SOFTWARE\WOW6432Node\Microsoft\CTF\TIP\{#ZimClsid}\LanguageProfile\{#ZimLangKey}\{#ZimProfileGuid}"; ValueType: string; ValueName: "IconFile"; ValueData: "{app}\tsf\{#ZimTsf32Name}"
Root: HKLM; Subkey: "SOFTWARE\WOW6432Node\Microsoft\CTF\TIP\{#ZimClsid}\LanguageProfile\{#ZimLangKey}\{#ZimProfileGuid}"; ValueType: dword; ValueName: "IconIndex"; ValueData: "0"
Root: HKLM; Subkey: "SOFTWARE\WOW6432Node\Microsoft\CTF\TIP\{#ZimClsid}\LanguageProfile\{#ZimLangKey}\{#ZimProfileGuid}"; ValueType: dword; ValueName: "Enable"; ValueData: "1"
Root: HKLM; Subkey: "SOFTWARE\WOW6432Node\Microsoft\CTF\TIP\{#ZimClsid}\Category\Category\{#ZimKeyboardCategory}\{#ZimClsid}"; ValueType: string; ValueName: ""; ValueData: ""
Root: HKLM; Subkey: "SOFTWARE\WOW6432Node\Microsoft\CTF\TIP\{#ZimClsid}\Category\Item\{#ZimClsid}"; ValueType: string; ValueName: ""; ValueData: "Zim 输入法"
Root: HKLM; Subkey: "SOFTWARE\WOW6432Node\Microsoft\CTF\TIP\{#ZimClsid}\Category\Item\{#ZimClsid}\{#ZimKeyboardCategory}"; ValueType: string; ValueName: ""; ValueData: ""

[Run]
Filename: "{sys}\WindowsPowerShell\v1.0\powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\setup\register-tsf.ps1"""; StatusMsg: "正在注册 Zim 输入法..."; Flags: runhidden waituntilterminated
Filename: "{app}\zim-voice.exe"; Parameters: "--ptt-daemon"; StatusMsg: "正在启动语音快捷键监听..."; Flags: nowait runhidden skipifsilent runasoriginaluser
Filename: "{app}\zim-desktop.exe"; Description: "启动 Zim 输入法设置"; Flags: nowait postinstall skipifsilent runasoriginaluser

[UninstallRun]
Filename: "{sys}\WindowsPowerShell\v1.0\powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\setup\unregister-tsf.ps1"""; Flags: runhidden waituntilterminated; RunOnceId: "UnregisterZimTsf"

[UninstallDelete]
Type: filesandordirs; Name: "{app}\tsf"
Type: filesandordirs; Name: "{app}\setup"
Type: filesandordirs; Name: "{userappdata}\zim\models\sensevoice"

[Code]
function StopZimProcesses(): Boolean;
var
  ResultCode: Integer;
  TaskKill: String;
begin
  TaskKill := ExpandConstant('{sys}\taskkill.exe');
  Exec(TaskKill, '/F /IM zim-voice.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Exec(TaskKill, '/F /IM zim-desktop.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Exec(TaskKill, '/F /IM zim-ime.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Result := True;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopZimProcesses();
  Result := '';
end;

function InitializeUninstall(): Boolean;
begin
  StopZimProcesses();
  Result := True;
end;
