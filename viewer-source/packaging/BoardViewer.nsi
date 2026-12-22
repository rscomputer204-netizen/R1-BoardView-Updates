; Installer source is kept with build tools, not in deliverable directories.
Unicode true
RequestExecutionLevel user
SetCompressor /SOLID lzma
!ifndef VERSION
  !error "Supply VERSION"
!endif
!ifndef VIEWER_BINARY
  !error "Supply VIEWER_BINARY"
!endif
!ifndef SETUP_OUTPUT
  !error "Supply SETUP_OUTPUT"
!endif
!define APP "BoardViewer"
!define COMPANY "R1 IT LAB"
!define UNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\R1-BoardViewer"
Name "${APP}"
OutFile "${SETUP_OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\BoardViewer"
InstallDirRegKey HKCU "Software\${COMPANY}\${APP}" "InstallDir"
BrandingText "${COMPANY}"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${APP}"
VIAddVersionKey "CompanyName" "${COMPANY}"
VIAddVersionKey "FileDescription" "BoardViewer Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "${COMPANY}"
!include "MUI2.nsh"
!define MUI_ICON "..\assets\icon.ico"
!define MUI_UNICON "..\assets\icon.ico"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\BoardViewer.exe"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Section "BoardViewer (required)"
  SectionIn RO
  SetOutPath "$INSTDIR"
  File /oname=BoardViewer.exe "${VIEWER_BINARY}"
  File "..\THIRD_PARTY_NOTICES.md"
  SetOutPath "$INSTDIR\licenses\pdfcraft"
  File "..\vendor\pdfcraft\LICENSE-MIT"
  File "..\vendor\pdfcraft\LICENSE-APACHE"
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortCut "$SMPROGRAMS\BoardViewer.lnk" "$INSTDIR\BoardViewer.exe"
  WriteRegStr HKCU "Software\${COMPANY}\${APP}" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayName" "BoardViewer"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTKEY}" "Publisher" "${COMPANY}"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayIcon" "$INSTDIR\BoardViewer.exe"
  WriteRegStr HKCU "${UNINSTKEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTKEY}" "UninstallString" '$\"$INSTDIR\Uninstall.exe$\"'
  WriteRegStr HKCU "${UNINSTKEY}" "QuietUninstallString" '$\"$INSTDIR\Uninstall.exe$\" /S'
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoRepair" 1
SectionEnd
Section "Desktop shortcut"
  CreateShortCut "$DESKTOP\BoardViewer.lnk" "$INSTDIR\BoardViewer.exe"
SectionEnd
!macro BoardExt EXT
  WriteRegStr HKCU "Software\Classes\.${EXT}\OpenWithProgids" "R1BoardViewer.Board" ""
!macroend
!macro RemoveExt EXT
  DeleteRegValue HKCU "Software\Classes\.${EXT}\OpenWithProgids" "R1BoardViewer.Board"
!macroend
!macro BoardTypes OP
  !insertmacro ${OP} tvw
  !insertmacro ${OP} fz
  !insertmacro ${OP} f2b
  !insertmacro ${OP} brd
  !insertmacro ${OP} cad
  !insertmacro ${OP} bdv
  !insertmacro ${OP} asc
  !insertmacro ${OP} bvr
  !insertmacro ${OP} bvr3
  !insertmacro ${OP} cst
!macroend
Section "Add to Open with for board files"
  WriteRegStr HKCU "Software\Classes\R1BoardViewer.Board" "" "Board file"
  WriteRegStr HKCU "Software\Classes\R1BoardViewer.Board\DefaultIcon" "" "$INSTDIR\BoardViewer.exe,0"
  WriteRegStr HKCU "Software\Classes\R1BoardViewer.Board\shell\open\command" "" '$\"$INSTDIR\BoardViewer.exe$\" $\"%1$\"'
  !insertmacro BoardTypes BoardExt
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd
Section "Uninstall"
  Delete "$DESKTOP\BoardViewer.lnk"
  Delete "$SMPROGRAMS\BoardViewer.lnk"
  Delete "$INSTDIR\BoardViewer.exe"
  Delete "$INSTDIR\THIRD_PARTY_NOTICES.md"
  Delete "$INSTDIR\licenses\pdfcraft\LICENSE-APACHE"
  Delete "$INSTDIR\licenses\pdfcraft\LICENSE-MIT"
  RMDir "$INSTDIR\licenses\pdfcraft"
  RMDir "$INSTDIR\licenses"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  !insertmacro BoardTypes RemoveExt
  DeleteRegKey HKCU "Software\Classes\R1BoardViewer.Board"
  DeleteRegKey HKCU "${UNINSTKEY}"
  DeleteRegKey HKCU "Software\${COMPANY}\${APP}"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd
