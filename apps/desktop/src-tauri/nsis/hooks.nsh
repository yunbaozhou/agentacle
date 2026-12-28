; Agentacle NSIS installer hooks.
;
; Install: deploys agt.exe + shell shims to %USERPROFILE%\.agentacle\bin and
;          prepends that directory to the per-user PATH (HKCU\Environment).
;          The pre-rename command `rtd` is deployed as an alias for agt. A
;          RuntimeDeck install left on the machine is not touched here: the
;          app retires its shims and PATH entry on first launch.
;
; Uninstall (two modes, user chooses via MessageBox):
;   "Keep data"  — remove shims, ~/.agentacle/, PATH entry only.
;                   Databases and config in %APPDATA%\Agentacle\ are preserved.
;   "Delete all" — above + remove %APPDATA%\Agentacle\ and
;                   %APPDATA%\dev.agentacle.desktop\ (Tauri WebView cache).
;
; PATH removal is robust:
;   - StrCmp (case-insensitive) for token comparison
;   - Strips trailing backslash from each PATH token before comparing
;   - Handles empty tokens, trailing semicolons, and single-entry PATH
;
; PATH is stored as REG_EXPAND_SZ so existing %VAR% entries are preserved.
; After editing we broadcast WM_SETTINGCHANGE so new shells pick it up without
; logout.

!include "LogicLib.nsh"
!include "WordFunc.nsh"

!define AGENTACLE_BIN "$PROFILE\.agentacle\bin"
!define AGENTACLE_HOME "$PROFILE\.agentacle"
!define AGENTACLE_DATA "$APPDATA\Agentacle"
!define AGENTACLE_TAURI "$APPDATA\dev.agentacle.desktop"
!define ENV_KEY "Environment"

; ── Install: deploy agt.exe + shims, then prepend PATH ──────────────────────
!macro NSIS_HOOK_POSTINSTALL
  Push $0
  Push $1
  Push $2
  Push $3
  Push $4

  ; ── Deploy agt.exe to ~/.agentacle/bin ──
  CreateDirectory "${AGENTACLE_BIN}"

  ; Copy the CLI binaries from the installer's bundled resources dir.
  ; Tauri v2 places bundle.resources at $INSTDIR\resources\.
  ; The binaries are included via the "resources/**/*" glob in tauri.conf.json
  ; (source: src-tauri/resources/binaries/, built by CI before tauri build).
  StrCpy $0 "$INSTDIR\resources\binaries\agt.exe"
  StrCpy $1 "${AGENTACLE_BIN}\agt.exe"
  IfFileExists $0 0 agentacle_aah_skip
    IfFileExists $1 0 agentacle_copy_agt
      ClearErrors
      FileOpen $4 $0 "r"
      IfErrors agentacle_copy_agt 0
      FileSeek $4 0 END $2
      FileClose $4
      ClearErrors
      FileOpen $4 $1 "r"
      IfErrors agentacle_copy_agt 0
      FileSeek $4 0 END $3
      FileClose $4
      StrCmp $2 $3 agentacle_aah_skip 0
    agentacle_copy_agt:
    ClearErrors
    CopyFiles /SILENT $0 $1
    IfErrors 0 agentacle_aah_skip
      MessageBox MB_ICONSTOP|MB_OK "Agentacle could not copy agt.exe to:$\r$\n$1$\r$\n$\r$\nPlease close any running Agentacle/agt processes and retry the installer."
      Abort
  agentacle_aah_skip:

  ; agentacle is a lightweight alias so the installer only carries one CLI binary.
  StrCpy $1 "${AGENTACLE_BIN}\agentacle.cmd"
  FileOpen $0 $1 "w"
  FileWrite $0 "@echo off$\r$\n"
  FileWrite $0 "agt %*$\r$\n"
  FileClose $0

  StrCpy $1 "${AGENTACLE_BIN}\agentacle.ps1"
  FileOpen $0 $1 "w"
  FileWrite $0 "agt @args$\r$\n"
  FileClose $0

  ; rtd was the command before the rename; keep it working as an alias.
  StrCpy $1 "${AGENTACLE_BIN}\rtd.cmd"
  FileOpen $0 $1 "w"
  FileWrite $0 "@echo off$\r$\n"
  FileWrite $0 "agt %*$\r$\n"
  FileClose $0

  StrCpy $1 "${AGENTACLE_BIN}\rtd.ps1"
  FileOpen $0 $1 "w"
  FileWrite $0 "agt @args$\r$\n"
  FileClose $0

  ; Remove legacy rd entrypoints from older builds.
  Delete "${AGENTACLE_BIN}\rd.exe"
  Delete "${AGENTACLE_BIN}\rd.cmd"
  Delete "${AGENTACLE_BIN}\rd.ps1"

  ; ── Deploy shell shims ──
  ; claude.cmd
  StrCpy $1 "${AGENTACLE_BIN}\claude.cmd"
  FileOpen $0 $1 "w"
  FileWrite $0 "@echo off$\r$\n"
  FileWrite $0 "agt claude %*$\r$\n"
  FileClose $0

  ; claude.ps1
  StrCpy $1 "${AGENTACLE_BIN}\claude.ps1"
  FileOpen $0 $1 "w"
  FileWrite $0 "agt claude @args$\r$\n"
  FileClose $0

  ; codex.cmd
  StrCpy $1 "${AGENTACLE_BIN}\codex.cmd"
  FileOpen $0 $1 "w"
  FileWrite $0 "@echo off$\r$\n"
  FileWrite $0 "agt codex %*$\r$\n"
  FileClose $0

  ; codex.ps1
  StrCpy $1 "${AGENTACLE_BIN}\codex.ps1"
  FileOpen $0 $1 "w"
  FileWrite $0 "agt codex @args$\r$\n"
  FileClose $0

  ; gemini.cmd
  StrCpy $1 "${AGENTACLE_BIN}\gemini.cmd"
  FileOpen $0 $1 "w"
  FileWrite $0 "@echo off$\r$\n"
  FileWrite $0 "agt gemini %*$\r$\n"
  FileClose $0

  ; gemini.ps1
  StrCpy $1 "${AGENTACLE_BIN}\gemini.ps1"
  FileOpen $0 $1 "w"
  FileWrite $0 "agt gemini @args$\r$\n"
  FileClose $0

  ; ── Prepend PATH if not already present ──
  ReadRegStr $0 HKCU "${ENV_KEY}" "Path"

  ${WordFind} "$0" "${AGENTACLE_BIN}" "E+1{" $1
  ${If} $1 == "${AGENTACLE_BIN}"
    Goto agentacle_path_done
  ${EndIf}

  ${If} $0 == ""
    StrCpy $0 "${AGENTACLE_BIN}"
  ${Else}
    StrCpy $0 "${AGENTACLE_BIN};$0"
  ${EndIf}
  WriteRegExpandStr HKCU "${ENV_KEY}" "Path" "$0"
  SendMessage ${HWND_BROADCAST} ${WM_WININICHANGE} 0 "STR:${ENV_KEY}" /TIMEOUT=1500

  agentacle_path_done:
  Pop $4
  Pop $3
  Pop $2
  Pop $1
  Pop $0
!macroend

; ── Pre-Uninstall: ask user, remove shims + PATH ─────────────────────────────
;
; $R0 is used as a global flag shared with NSIS_HOOK_POSTUNINSTALL:
;   $R0 = 1 → "Delete all" mode  (remove app data too)
;   $R0 = 0 → "Keep data" mode   (only remove shims + PATH)
;
; The in-app "disable takeover" toggle (Rust winreg, unit-tested) is the primary
; removal path; this is the fallback for when the user uninstalls via Windows
; Settings without disabling takeover first.
!macro NSIS_HOOK_PREUNINSTALL
  Push $0 ; current PATH from registry
  Push $1 ; rebuilt PATH (without our entry)
  Push $2 ; current token from WordFind
  Push $3 ; loop index
  Push $4 ; token count
  Push $5 ; normalized token (trailing \ stripped) for comparison

  ; ── Ask user: keep data or delete all? ──
  ; MB_YESNOCANCEL: Yes=6 (delete all), No=7 (keep data), Cancel=2 (abort)
  MessageBox MB_YESNOCANCEL|MB_ICONQUESTION \
    "是否同时删除所有 Agentacle 用户数据（数据库、配置、缓存）？$\n$\n$\n选择「是」彻底清除，跟没装过一样。$\n选择「否」仅移除命令行代理，保留用户数据。$\n选择「取消」中止卸载。" \
    IDYES agentacle_mode_full IDNO agentacle_mode_keep
    Abort ; Cancel → abort uninstall entirely

  agentacle_mode_full:
    StrCpy $R0 1
    Goto agentacle_mode_done
  agentacle_mode_keep:
    StrCpy $R0 0
  agentacle_mode_done:

  ; ── Remove CLI binaries and shim files ──
  Delete "${AGENTACLE_BIN}\agt.exe"
  Delete "${AGENTACLE_BIN}\agt.cmd"
  Delete "${AGENTACLE_BIN}\agt.ps1"
  Delete "${AGENTACLE_BIN}\agentacle.exe"
  Delete "${AGENTACLE_BIN}\agentacle.cmd"
  Delete "${AGENTACLE_BIN}\agentacle.ps1"
  Delete "${AGENTACLE_BIN}\rtd.cmd"
  Delete "${AGENTACLE_BIN}\rtd.ps1"
  Delete "${AGENTACLE_BIN}\rd.exe"
  Delete "${AGENTACLE_BIN}\rd.cmd"
  Delete "${AGENTACLE_BIN}\rd.ps1"
  Delete "${AGENTACLE_BIN}\claude.cmd"
  Delete "${AGENTACLE_BIN}\claude.ps1"
  Delete "${AGENTACLE_BIN}\codex.cmd"
  Delete "${AGENTACLE_BIN}\codex.ps1"
  Delete "${AGENTACLE_BIN}\gemini.cmd"
  Delete "${AGENTACLE_BIN}\gemini.ps1"

  ; Remove the entire ~/.agentacle/ directory recursively.
  ; This includes bin/, backups/, .pick_runtime, and any other artifacts.
  ; Both modes clean this — it's all installation artifacts, not user data.
  ; User data lives in %APPDATA%\Agentacle\ (handled separately below).
  RMDir /r "${AGENTACLE_HOME}"

  ; ── Strip our entry from PATH ──
  ReadRegStr $0 HKCU "${ENV_KEY}" "Path"
  ${If} $0 == ""
    Goto agentacle_strip_skip
  ${EndIf}

  ; Count tokens
  ${WordFind} "$0" ";" "#" $4
  ${If} $4 == 0
    Goto agentacle_strip_skip
  ${EndIf}

  StrCpy $1 ""   ; rebuilt PATH
  StrCpy $3 1    ; loop index (1-based for WordFind)

  agentacle_strip_loop:
    ${WordFind} "$0" ";" "+$3" $2

    ${If} $2 != ""
      ; Strip trailing backslash from token for comparison
      StrLen $5 $2
      IntOp $5 $5 - 1
      StrCpy $5 $2 1 $5       ; $5 = last char of token

      ${If} $5 == "\"
        StrCpy $5 $2 -1       ; $5 = token without trailing backslash
      ${Else}
        StrCpy $5 $2          ; $5 = token as-is
      ${EndIf}

      ; StrCmp is case-insensitive by default — handles C:\Users\Alice
      ; vs C:\Users\ALICE mismatches.
      StrCmp $5 "${AGENTACLE_BIN}" agentacle_strip_skip_token 0

      ; Not our dir — keep it
      ${If} $1 == ""
        StrCpy $1 "$2"
      ${Else}
        StrCpy $1 "$1;$2"
      ${EndIf}
    ${EndIf}
    agentacle_strip_skip_token:

    IntOp $3 $3 + 1
    ${If} $3 <= $4
      Goto agentacle_strip_loop
    ${EndIf}

  agentacle_strip_done:
  WriteRegExpandStr HKCU "${ENV_KEY}" "Path" "$1"
  SendMessage ${HWND_BROADCAST} ${WM_WININICHANGE} 0 "STR:${ENV_KEY}" /TIMEOUT=1500

  agentacle_strip_skip:
  Pop $5
  Pop $4
  Pop $3
  Pop $2
  Pop $1
  Pop $0
!macroend

; ── Post-Uninstall: conditionally remove app data ────────────────────────────
;
; Runs after Tauri's main uninstall has removed the install directory,
; shortcuts, and the uninstaller registry entry. $R0 is the mode flag set
; by NSIS_HOOK_PREUNINSTALL (1 = delete all, 0 = keep data).
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $R0 == 1
    ; ── "Delete all" mode: remove user databases, secrets, and WebView cache ──
    RMDir /r "${AGENTACLE_DATA}"
    RMDir /r "${AGENTACLE_TAURI}"
  ${EndIf}
!macroend
