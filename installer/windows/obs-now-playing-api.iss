#ifndef MyAppVersion
  #define MyAppVersion "0.2.2"
#endif

#ifndef PluginSourceDir
  #define PluginSourceDir "..\..\staging\obs-now-playing-api"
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
UsePreviousAppDir=no
DisableDirPage=no
AppendDefaultDirName=yes
AllowRootDirectory=no
DirExistsWarning=no
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=admin
CloseApplications=yes
CloseApplicationsFilter=obs64.exe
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
Source: "{#PluginSourceDir}\obs-now-playing-api.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#PluginSourceDir}\data\*"; DestDir: "{app}\data"; Flags: ignoreversion recursesubdirs createallsubdirs

[Messages]
WelcomeLabel2=This will install obs-now-playing-api {#MyAppVersion} for OBS Studio 33.0 or newer.%n%nStandard OBS installs use C:\ProgramData\obs-studio\plugins\obs-now-playing-api (requires administrator privileges). For OBS Portable Mode, either extract obs-now-playing-api-windows-x64.zip or point the destination picker to <portable-root>\plugins.
