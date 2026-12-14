!macro HanaloomProgramBusy
  StrCpy $R2 "程序文件正在使用。请等待任务结束，从主窗口或系统托盘退出 ${PRODUCTNAME}，释放文件后重试。"
  ${If} ${Silent}
    !insertmacro WriteErrorToConsole "$R2$\n"
  ${Else}
    MessageBox MB_ICONEXCLAMATION|MB_OK "$R2"
  ${EndIf}
  SetErrorLevel 2
  Quit
!macroend

!macro HanaloomProgramUse path
  StrCpy $0 0
  ${If} ${FileExists} "${path}"
    !insertmacro RestartManager_StartSession $R1
    StrCpy $0 1
    ${If} $R1 != ""
      !insertmacro RestartManager_RegisterFile $R1 "${path}"
      ${If} $0 = 0
        System::Call 'RSTRTMGR::RmGetList(i $R1, *i 0, *i 0, p 0, *i 0) i .r0'
      ${EndIf}
      !insertmacro RestartManager_EndSession $R1
    ${EndIf}
  ${EndIf}
!macroend

; 安装和卸载都只查询 Restart Manager，避免 Tauri 强行结束后台任务。
!macroundef CheckIfAppIsRunning
!macro CheckIfAppIsRunning path productName
  !insertmacro HanaloomProgramUse "${path}"
  ${If} $0 <> 0
    !insertmacro HanaloomProgramBusy
  ${EndIf}
!macroend

Function HanaloomCheckBeforeMaintenance
  ; 应用内升级先等待交接进程退出，随后仍以 Restart Manager 核对使用情况。
  ${If} $UpdateMode == 1
    ${GetOptions} $CMDLINE "/HANALOOM-WAIT=" $0
    ${IfNot} ${Errors}
      System::Call 'kernel32::OpenProcess(i 0x100000, i 0, i r0) p .r1'
      ${If} $1 != 0
        System::Call 'kernel32::WaitForSingleObject(p r1, i 5000) i .r0'
        System::Call 'kernel32::CloseHandle(p r1)'
        ${If} $0 != 0
          !insertmacro HanaloomProgramBusy
        ${EndIf}
      ${EndIf}
    ${EndIf}
  ${EndIf}
  ReadRegStr $R3 SHCTX "${MANUPRODUCTKEY}" ""
  ${If} $R3 != ""
    ReadRegStr $R4 SHCTX "${UNINSTKEY}" "MainBinaryName"
    ${If} $R4 == ""
      StrCpy $R4 "${MAINBINARYNAME}.exe"
    ${EndIf}
    !insertmacro CheckIfAppIsRunning "$R3\$R4" "${PRODUCTNAME}"
  ${EndIf}
  ClearErrors
FunctionEnd

; 查询后仍可能出现共享冲突，复制失败时不能跳过主程序并写入新版本登记。
AllowSkipFiles off
