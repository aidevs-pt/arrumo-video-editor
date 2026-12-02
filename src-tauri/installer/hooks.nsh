; Included by Tauri's installer template before its pages. The Spanish and Portuguese welcome and
; finish titles take three lines in the bold title font; the default room is two.
!define MUI_WELCOMEPAGE_TITLE_3LINES
!define MUI_FINISHPAGE_TITLE_3LINES

; Agents keep arrumo-workspaces (Arrumo's MCP server) running from the install folder, and Windows
; won't replace or delete a running program. Stop only the copies in this folder, before installing
; or uninstalling. A failure here is ignored: nsExec never aborts the installer, the timeout keeps a
; hung PowerShell from stalling it, and the copy step still offers to retry a locked file.
!macro ARRUMO_STOP_HELPER
  nsExec::Exec /TIMEOUT=15000 `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "Get-Process arrumo-workspaces -ErrorAction SilentlyContinue | Where-Object { $$_.Path -like '$INSTDIR\*' } | Stop-Process -Force -ErrorAction SilentlyContinue"`
  Pop $0
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro ARRUMO_STOP_HELPER
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro ARRUMO_STOP_HELPER
!macroend
