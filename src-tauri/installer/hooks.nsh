; Included by Tauri's installer template before its pages. The Spanish and Portuguese welcome and
; finish titles take three lines in the bold title font; the default room is two.
!define MUI_WELCOMEPAGE_TITLE_3LINES
!define MUI_FINISHPAGE_TITLE_3LINES

; Agents keep arrumo-workspaces (Arrumo's MCP server) running from the install folder, and it may
; be rendering with the bundled FFmpeg. Windows won't replace or delete a running program.
;
; The installer is a 32-bit program, so it starts 32-bit PowerShell, which can't read the path of a
; 64-bit process from Get-Process. Win32_Process can. The folder travels in an environment variable
; because a quote in it (a user named O'Neill) would end a quoted string. The main app is left to
; the template, which asks before closing it.
;
; Only Arrumo's programs are listed, which keeps a first start of PowerShell quick. A failure here
; is ignored: nsExec never aborts the installer, and the timeout keeps a hung PowerShell from
; stalling it.
!macro ARRUMO_STOP_HELPERS
  Push $0
  System::Call 'kernel32::SetEnvironmentVariable(t "ARRUMO_INSTALL_DIR", t "$INSTDIR")'
  nsExec::Exec /TIMEOUT=60000 `"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "Get-CimInstance Win32_Process -Filter 'Name LIKE ''arrumo-%''' | Where-Object { $$_.ExecutablePath -and $$_.Name -ne '${MAINBINARYNAME}.exe' -and $$_.ExecutablePath.StartsWith($$env:ARRUMO_INSTALL_DIR + '\', 'OrdinalIgnoreCase') } | ForEach-Object { Stop-Process -Id $$_.ProcessId -Force -ErrorAction SilentlyContinue; Wait-Process -Id $$_.ProcessId -Timeout 10 -ErrorAction SilentlyContinue }"`
  Pop $0
  Pop $0
!macroend

; An agent may start the server again before the copy step, or PowerShell may be unavailable.
; Windows lets a running program be renamed, so one still running moves aside and keeps running,
; and the new copy goes in its place. Arrumo deletes the moved copy at its next launch.
!macro ARRUMO_MOVE_ASIDE NAME
  Push $0
  Delete "$INSTDIR\${NAME}.exe.old"
  Delete "$INSTDIR\${NAME}.exe.old2"
  ${If} ${FileExists} "$INSTDIR\${NAME}.exe"
    ClearErrors
    FileOpen $0 "$INSTDIR\${NAME}.exe" a
    ${If} ${Errors}
      ${IfNot} ${FileExists} "$INSTDIR\${NAME}.exe.old"
        Rename "$INSTDIR\${NAME}.exe" "$INSTDIR\${NAME}.exe.old"
      ${Else}
        Rename "$INSTDIR\${NAME}.exe" "$INSTDIR\${NAME}.exe.old2"
      ${EndIf}
    ${Else}
      FileClose $0
    ${EndIf}
  ${EndIf}
  Pop $0
!macroend

; The beta's helpers end in -beta. Each copy has its own folder, so the other copy's names are
; never found there and are skipped.
!macro ARRUMO_MOVE_ASIDE_HELPERS
  !insertmacro ARRUMO_MOVE_ASIDE "arrumo-workspaces"
  !insertmacro ARRUMO_MOVE_ASIDE "arrumo-ffmpeg"
  !insertmacro ARRUMO_MOVE_ASIDE "arrumo-ffprobe"
  !insertmacro ARRUMO_MOVE_ASIDE "arrumo-workspaces-beta"
  !insertmacro ARRUMO_MOVE_ASIDE "arrumo-ffmpeg-beta"
  !insertmacro ARRUMO_MOVE_ASIDE "arrumo-ffprobe-beta"
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro ARRUMO_STOP_HELPERS
  !insertmacro ARRUMO_MOVE_ASIDE_HELPERS
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro ARRUMO_STOP_HELPERS
  !insertmacro ARRUMO_MOVE_ASIDE_HELPERS
!macroend

; A copy moved aside while still running can only be deleted once it exits.
!macro ARRUMO_DELETE_MOVED NAME
  Delete /REBOOTOK "$INSTDIR\${NAME}.exe.old"
  Delete /REBOOTOK "$INSTDIR\${NAME}.exe.old2"
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  !insertmacro ARRUMO_DELETE_MOVED "arrumo-workspaces"
  !insertmacro ARRUMO_DELETE_MOVED "arrumo-ffmpeg"
  !insertmacro ARRUMO_DELETE_MOVED "arrumo-ffprobe"
  !insertmacro ARRUMO_DELETE_MOVED "arrumo-workspaces-beta"
  !insertmacro ARRUMO_DELETE_MOVED "arrumo-ffmpeg-beta"
  !insertmacro ARRUMO_DELETE_MOVED "arrumo-ffprobe-beta"
  RMDir "$INSTDIR"
!macroend
