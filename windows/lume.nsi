Unicode true
Name "Lume"
RequestExecutionLevel user
SetCompressor /SOLID lzma

!include "MUI2.nsh"
!include "x64.nsh"

!ifndef APP_ID
  !define APP_ID "Lume"
!endif
!ifndef LUME_BINARY
  !define LUME_BINARY "..\target\release\Lume.exe"
!endif
!ifndef LUME_OUTPUT
  !define LUME_OUTPUT "..\dist\Lume-Windows-x64-Setup.exe"
!endif
!ifndef LUME_VERSION
  !define LUME_VERSION "0.10.0"
!endif

!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}"
!define MUI_ICON "..\assets\lume.ico"
!define MUI_UNICON "..\assets\lume.ico"

OutFile "${LUME_OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\${APP_ID}"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"
VIProductVersion "${LUME_VERSION}.0"
VIAddVersionKey /LANG=1033 "ProductName" "Lume"
VIAddVersionKey /LANG=1033 "FileDescription" "Lume Setup"
VIAddVersionKey /LANG=1033 "FileVersion" "${LUME_VERSION}"
VIAddVersionKey /LANG=1033 "ProductVersion" "${LUME_VERSION}"
VIAddVersionKey /LANG=1033 "CompanyName" "Lume"
VIAddVersionKey /LANG=1033 "LegalCopyright" "Lume"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\Lume.exe"
!define MUI_FINISHPAGE_RUN_NOTCHECKED
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "This installer requires 64-bit Windows." /SD IDOK
    Abort
  ${EndIf}
  SetShellVarContext current
FunctionEnd

Section "Lume" Program
  SectionIn RO
  SetOutPath "$INSTDIR"
  SetOverwrite try
  ClearErrors
!ifdef LUME_CHROMIUM_FILES
  File /oname=Lume.exe "${LUME_CHROMIUM_FILES}\Lume.exe"
!else
  File /oname=Lume.exe "${LUME_BINARY}"
!endif
  IfErrors 0 +3
    MessageBox MB_ICONSTOP "Close Lume before installing an update." /SD IDOK
    Abort
  SetOverwrite on
!ifdef LUME_CHROMIUM_FILES
  File "${LUME_CHROMIUM_FILES}\*.dll"
  File "${LUME_CHROMIUM_FILES}\*.pak"
  File "${LUME_CHROMIUM_FILES}\*.bin"
  File "${LUME_CHROMIUM_FILES}\*.dat"
  File "${LUME_CHROMIUM_FILES}\vk_swiftshader_icd.json"
  File "${LUME_CHROMIUM_FILES}\CREDITS.html"
  File "${LUME_CHROMIUM_FILES}\CEF-LICENSE.txt"
  SetOutPath "$INSTDIR\locales"
  File "${LUME_CHROMIUM_FILES}\locales\*.pak"
  SetOutPath "$INSTDIR"
!endif
  File "..\assets\Inter-OFL.txt"
  File "..\assets\Lucide-LICENSE.txt"
  File "..\THIRD_PARTY_NOTICES.md"
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  CreateDirectory "$SMPROGRAMS\${APP_ID}"
  CreateShortcut "$SMPROGRAMS\${APP_ID}\Lume.lnk" "$INSTDIR\Lume.exe"

  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "Lume"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${LUME_VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\Lume.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "Lume"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
SectionEnd

Section /o "Desktop shortcut" DesktopShortcut
  CreateShortcut "$DESKTOP\${APP_ID}.lnk" "$INSTDIR\Lume.exe"
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  ClearErrors
  Delete "$INSTDIR\Lume.exe"
  IfErrors 0 +3
    MessageBox MB_ICONSTOP "Close Lume before uninstalling." /SD IDOK
    Abort

  Delete "$DESKTOP\${APP_ID}.lnk"
  Delete "$SMPROGRAMS\${APP_ID}\Lume.lnk"
  RMDir "$SMPROGRAMS\${APP_ID}"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  Delete "$INSTDIR\Inter-OFL.txt"
  Delete "$INSTDIR\Lucide-LICENSE.txt"
  Delete "$INSTDIR\THIRD_PARTY_NOTICES.md"
  Delete "$INSTDIR\Uninstall.exe"
!ifdef LUME_CHROMIUM_FILES
  Delete "$INSTDIR\lume.dll"
  Delete "$INSTDIR\libcef.dll"
  Delete "$INSTDIR\chrome_elf.dll"
  Delete "$INSTDIR\d3dcompiler_47.dll"
  Delete "$INSTDIR\dxcompiler.dll"
  Delete "$INSTDIR\vk_swiftshader.dll"
  Delete "$INSTDIR\vulkan-1.dll"
  Delete "$INSTDIR\vk_swiftshader_icd.json"
  Delete "$INSTDIR\icudtl.dat"
  Delete "$INSTDIR\v8_context_snapshot.bin"
  Delete "$INSTDIR\chrome_100_percent.pak"
  Delete "$INSTDIR\chrome_200_percent.pak"
  Delete "$INSTDIR\resources.pak"
  Delete "$INSTDIR\CREDITS.html"
  Delete "$INSTDIR\CEF-LICENSE.txt"
  Delete "$INSTDIR\locales\*.pak"
  RMDir "$INSTDIR\locales"
!endif
  RMDir "$INSTDIR"
SectionEnd
