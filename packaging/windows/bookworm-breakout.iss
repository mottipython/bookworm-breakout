; Build: ISCC /DAppVersion=0.7.3 /DStageDir=<folder with the exes> bookworm-breakout.iss
#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef StageDir
  #define StageDir "..\..\dist\stage"
#endif

[Setup]
AppId={{6F1B7C52-3A0E-4D5B-9C4E-B00C0B3E4A21}
AppName=Bookworm Breakout
AppVersion={#AppVersion}
AppPublisher=Motti Schleider
AppPublisherURL=https://github.com/mottipython/bookworm-breakout
AppSupportURL=https://github.com/mottipython/bookworm-breakout/issues
DefaultDirName={autopf}\Bookworm Breakout
DefaultGroupName=Bookworm Breakout
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
LicenseFile=..\..\LICENSE
InfoBeforeFile=..\..\PRIVACY.md
SetupIconFile=..\..\assets\icon.ico
UninstallDisplayIcon={app}\bookworm-breakout-gui.exe
OutputDir=..\..\dist
OutputBaseFilename=bookworm-breakout-setup-x86_64
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
WizardStyle=modern
DisableWelcomePage=no
WizardImageFile=art\wizard-100.bmp,art\wizard-150.bmp,art\wizard-200.bmp
WizardSmallImageFile=art\small-100.bmp,art\small-150.bmp,art\small-200.bmp
DisableProgramGroupPage=yes
Compression=lzma2
SolidCompression=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Messages]
WelcomeLabel1=Bookworm Breakout!
WelcomeLabel2=You bought 'em. Let's let 'em out.%n%nThis installs [name/ver] and gets it ready to bust your audiobooks out of their little cage.%n%nUse it on books you own, please. The worm has a conscience.
WizardLicense=The fine print
LicenseLabel=Longer than a novella, but the plot is simple: it stays free for everyone.
LicenseLabel3=Do you agree to the terms? Free as in freedom, free as in beer, and it stays that way.
WizardSelectDir=Pick a hideout
SelectDirLabel3=Setup will tuck Bookworm Breakout into the folder below.
WizardSelectTasks=Extras
WizardReady=Ready to bust your books out?
ReadyLabel1=Everything is packed and the tunnel is dug.
ReadyLabel2a=Click Install to start the breakout, or Back to fiddle with the plan.
ReadyLabel2b=Click Install to start the breakout.
WizardInstalling=Digging the tunnel
InstallingLabel=Hold tight while [name] sneaks onto your computer.
StatusExtractFiles=Sharpening the file...
StatusCreateIcons=Hiding shortcuts in plain sight...
StatusRegisterFiles=Teaching the worm some tricks...
StatusRollback=Filling the tunnel back in...
FinishedHeadingLabel=FREE!
FinishedLabel=[name] is installed. Open it, sign in, and start busting books out.
ClickFinish=Click Finish to leave the building.
ConfirmUninstall=Leaving so soon? Your freed books stay free.%n%nRemove %1 and all its parts?
UninstallStatusLabel=Chickening out of %1...
UninstalledAll=%1 is gone. Your freed books stay free. Come back any time.
UninstalledMost=%1 is gone, though a few bits were left behind. You can delete them yourself.

[CustomMessages]
DesktopIcon=Put a worm on my desktop
LaunchIt=Launch it now and bust something out!

[Tasks]
Name: "desktopicon"; Description: "{cm:DesktopIcon}"; Flags: unchecked

[Files]
Source: "{#StageDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\Bookworm Breakout"; Filename: "{app}\bookworm-breakout-gui.exe"
Name: "{group}\Uninstall Bookworm Breakout"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Bookworm Breakout"; Filename: "{app}\bookworm-breakout-gui.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\bookworm-breakout-gui.exe"; Description: "{cm:LaunchIt}"; Flags: nowait postinstall skipifsilent
