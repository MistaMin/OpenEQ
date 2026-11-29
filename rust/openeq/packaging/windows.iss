; Windows installer. Built by the rust-builds workflow: ISCC -DVersion=x.y.z -DStage=<folder> windows.iss
[Setup]
AppId=com.opengrid.openeq
AppName=OpenEQ
AppVersion={#Version}
AppPublisher=OpenGrid
AppPublisherURL=https://opengrid.studio
AppCopyright=Copyright (c) 2026 Marcos Quirino Deida
DefaultDirName={commonpf}\OpenEQ
DisableDirPage=yes
LicenseFile=..\BINARY_LICENSE.txt
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
PrivilegesRequired=admin
Compression=lzma2
SolidCompression=yes
OutputDir=..\out
OutputBaseFilename=OpenEQ-{#Version}-windows-x64-setup
[Types]
Name: "full"; Description: "All formats"
Name: "custom"; Description: "Choose formats"; Flags: iscustom
[Components]
Name: "vst3"; Description: "VST3"; Types: full custom
Name: "clap"; Description: "CLAP"; Types: full custom
Name: "lv2"; Description: "LV2"; Types: full custom
[Files]
Source: "{#Stage}\OpenEQ.vst3\*"; DestDir: "{commoncf}\VST3\OpenEQ.vst3"; Flags: recursesubdirs ignoreversion; Components: vst3
Source: "{#Stage}\OpenEQ.clap"; DestDir: "{commoncf}\CLAP"; Flags: ignoreversion; Components: clap
Source: "{#Stage}\OpenEQ.lv2\*"; DestDir: "{commoncf}\LV2\OpenEQ.lv2"; Flags: recursesubdirs ignoreversion; Components: lv2
Source: "{#Stage}\LICENSE"; DestDir: "{app}"
Source: "{#Stage}\BINARY_LICENSE.txt"; DestDir: "{app}"
Source: "{#Stage}\THIRD_PARTY_LICENSES.md"; DestDir: "{app}"
Source: "{#Stage}\SourceSansPro-OFL.txt"; DestDir: "{app}"
Source: "{#Stage}\README.md"; DestDir: "{app}"
