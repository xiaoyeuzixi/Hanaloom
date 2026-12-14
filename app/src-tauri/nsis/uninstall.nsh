!define MUI_CUSTOMFUNCTION_GUIINIT HanaloomCheckBeforeMaintenance

!macro NSIS_HOOK_PREFINISHPAGE
  ; 此时 Tauri 已加载进程宏，安装和卸载段还未生成。
  !include "${TAURIDIR}\nsis\process-guard.nsh"
!macroend

!macro NSIS_HOOK_PREINSTALL
  ; 选择新目录时也保护登记的旧安装。
  Call HanaloomCheckBeforeMaintenance
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ; 先确认主程序已删除，再清理登记和数据。短暂的共享锁有机会在重试时释放。
  StrCpy $R0 0
  retry_main_binary:
    !insertmacro HanaloomProgramUse "$INSTDIR\${MAINBINARYNAME}.exe"
    ${If} $0 = 0
      Delete "$INSTDIR\${MAINBINARYNAME}.exe"
      IfFileExists "$INSTDIR\${MAINBINARYNAME}.exe" 0 main_binary_removed
    ${EndIf}
    IntOp $R0 $R0 + 1
    IntCmp $R0 6 main_binary_locked 0 main_binary_locked
    Sleep 100
    Goto retry_main_binary
  main_binary_locked:
    !insertmacro HanaloomProgramBusy
  main_binary_removed:
    ClearErrors
!macroend
