; Runs the installer hooks the way Tauri's template does, then copies NEW_EXE over
; arrumo-workspaces.exe in INSTALL_DIR. With MOVE_ONLY it skips stopping processes, as when an agent
; starts the server again before the copy step. Built and run by the Desktop workflow on Windows.
Unicode true
!include LogicLib.nsh
!include FileFunc.nsh
!define MAINBINARYNAME "arrumo-desktop"
!include "..\hooks.nsh"

Name "Arrumo hooks test"
OutFile "${OUT_FILE}"
InstallDir "${INSTALL_DIR}"
RequestExecutionLevel user
SilentInstall silent

Section
  !ifdef MOVE_ONLY
    !insertmacro ARRUMO_MOVE_ASIDE_HELPERS
  !else
    !insertmacro NSIS_HOOK_PREINSTALL
  !endif
  SetOverwrite try
  File "/oname=$INSTDIR\arrumo-workspaces.exe" "${NEW_EXE}"
SectionEnd
