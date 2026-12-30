#ifndef MyAppVersion
  #define MyAppVersion "0.2.0"
#endif

#ifndef SourceDir
  #define SourceDir "..\..\dist\obs-now-playing-api"
#endif

#ifndef OutputDir
  #define OutputDir "..\..\dist"
#endif

[Setup]
AppId={{7E4A2F9C-3B81-4D65-9E12-A8C4F10B6D39}
AppName=obs-now-playing-api
AppVersion={#MyAppVersion}
AppVerName=obs-now-playing-api {#MyAppVersion}
AppPublisher=PolygonPrincess
AppPublisherURL=https://github.com/PolygonPrincess/obs-now-playing-api
AppSupportURL=https://github.com/PolygonPrincess/obs-now-playing-api/issues
DefaultDirName={commonappdata}\obs-studio\plugins\obs-now-playing-api
DisableDirPage=no
DirExistsWarning=no
AppendDefaultDirName=no
UsePreviousAppDir=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=dialog
CloseApplications=yes
LicenseFile=..\..\LICENSE
OutputDir={#OutputDir}
OutputBaseFilename=obs-now-playing-api-windows-x64-installer
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
UninstallDisplayName=obs-now-playing-api (OBS Studio 33+ Plugin)

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Files]
Source: "{#SourceDir}\obs-now-playing-api.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\data\*"; DestDir: "{app}\data"; Flags: ignoreversion recursesubdirs createallsubdirs

[Messages]
WelcomeLabel2=This will install obs-now-playing-api {#MyAppVersion} for OBS Studio 33.0 or newer.%n%nStandard OBS installs use C:\ProgramData\obs-studio\plugins\obs-now-playing-api. If you use OBS Portable Mode, choose <portable-root>\plugins\obs-now-playing-api on the destination screen (admin elevation is not required for user-writable folders).
