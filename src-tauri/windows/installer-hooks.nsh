; Fireplace installer hooks (included by Tauri's NSIS template).
;
; Tauri always creates the Start Menu shortcut (that is what Windows search finds),
; but by default only creates the desktop shortcut through an optional checkbox on the
; finish page. Fireplace always creates both on a fresh install.

; Drop the "Create desktop shortcut" checkbox: the shortcut is made unconditionally below.
!macro NSIS_HOOK_PREFINISHPAGE
  !undef MUI_FINISHPAGE_SHOWREADME
  !undef MUI_FINISHPAGE_SHOWREADME_TEXT
  !undef MUI_FINISHPAGE_SHOWREADME_FUNCTION
!macroend

; Runs at the end of the install section for every install mode. Tauri's own function
; skips updates (so a user who deleted the shortcut doesn't get it back on every update)
; and the /NS "no shortcuts" flag.
!macro NSIS_HOOK_POSTINSTALL
  Call CreateOrUpdateDesktopShortcut
!macroend
