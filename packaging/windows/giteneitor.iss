; The installer for Windows: iscc /DVersion=1.2.3 packaging\windows\giteneitor.iss
; It installs for the current user, so it does not ask for an administrator.
;
; To sign (the exe, the installer and the uninstaller), define a Sign Tool called giteneitor and pass /DSign:
;   iscc /DVersion=1.2.3 /DSign "/Sgiteneitor=<command, with $f where the file goes>" packaging\windows\giteneitor.iss
; See packaging/README.md and scripts/sign-windows.ps1. Without /DSign nothing is signed.

#ifndef Version
  #error Which version? Use /DVersion=1.2.3
#endif

#ifdef Sign
  #define SignFlag " signonce"
#else
  #define SignFlag ""
#endif

[Setup]
AppId={{6E0C1B7C-3B0B-4C55-9F0D-5B7E1C1C9A42}
AppName=Giteneitor
AppVersion={#Version}
AppPublisher=MaquinaTech
AppPublisherURL=https://github.com/MaquinaTech/giteneitor
AppSupportURL=https://github.com/MaquinaTech/giteneitor/issues
VersionInfoVersion={#Version}
DefaultDirName={autopf}\Giteneitor
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
; The app creates it (instance.rs): it cannot be replaced while it runs, and it may be in the middle of a push.
AppMutex=Giteneitor
CloseApplications=no
SourceDir=..\..
OutputDir=target\packages
OutputBaseFilename=Giteneitor-{#Version}-windows-x64-setup
SetupIconFile=packaging\icons\giteneitor.ico
UninstallDisplayIcon={app}\Giteneitor.exe
ShowLanguageDialog=auto
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
#ifdef Sign
SignTool=giteneitor
SignedUninstaller=yes
#endif

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "target\release\giteneitor.exe"; DestDir: "{app}"; DestName: "Giteneitor.exe"; Flags: ignoreversion{#SignFlag}
Source: "LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Giteneitor"; Filename: "{app}\Giteneitor.exe"
Name: "{autodesktop}\Giteneitor"; Filename: "{app}\Giteneitor.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\Giteneitor.exe"; Description: "{cm:LaunchProgram,Giteneitor}"; Flags: nowait postinstall skipifsilent
