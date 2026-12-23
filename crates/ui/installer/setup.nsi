; Only unpacks the two programs and starts the app, which shows the installer's window
; itself (src/installer.rs). Without a window: fireknock_<version>_x64-setup.exe /S
Unicode true
SetCompressor /SOLID lzma
!include FileFunc.nsh
!include LogicLib.nsh

; Named here because a backslash straight before a placeholder switches it off.
!define APP "{{main_binary_name}}.exe"

Name "{{product_name}}"
OutFile "{{out_file}}"
Icon "{{installer_icon}}"
RequestExecutionLevel user
SilentInstall silent
ManifestDPIAware true

VIProductVersion "{{version_with_build}}"
VIAddVersionKey "ProductName" "{{product_name}}"
VIAddVersionKey "CompanyName" "{{manufacturer}}"
VIAddVersionKey "FileDescription" "{{product_name}} setup"
VIAddVersionKey "LegalCopyright" "{{copyright}}"
VIAddVersionKey "FileVersion" "{{version}}"
VIAddVersionKey "ProductVersion" "{{version}}"

Section
  InitPluginsDir
  SetOutPath "$PLUGINSDIR"
  File "/oname=${APP}" "{{main_binary_path}}"
  {{#each binaries}}
  File /a "/oname={{this}}" "{{unescape_dollar_sign @key}}"
  {{/each}}
  ; This folder is deleted at the end, so nothing may be using it then.
  SetOutPath "$TEMP"
  ${GetParameters} $0
  ClearErrors
  ExecWait '"$PLUGINSDIR\${APP}" --install $0' $1
  ${If} ${Errors}
    MessageBox MB_ICONSTOP "{{product_name}} setup could not start. Download it again, or allow it in your antivirus." /SD IDOK
    StrCpy $1 1
  ${EndIf}
  SetErrorLevel $1
SectionEnd
