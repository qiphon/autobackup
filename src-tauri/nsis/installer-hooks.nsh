; Use one launch choice on the interactive finish page. Keep Tauri's native
; shortcut checkbox, but remove its independent "Run as user" action.
!macro NSIS_HOOK_PREFINISHPAGE
  !undef MUI_FINISHPAGE_RUN
  !undef MUI_FINISHPAGE_RUN_FUNCTION
  !insertmacro MUI_FINISHPAGE_INTERFACE
  !define MUI_PAGE_CUSTOMFUNCTION_SHOW AutoBackupShowLaunchOptions
  !define MUI_PAGE_CUSTOMFUNCTION_LEAVE AutoBackupLaunch

  !define /ifndef AUTOBACKUP_ADMIN_VERB "runas"
  Var LaunchChoice
  Var RunNormal
  Var RunAsAdmin
  Var SkipLaunch
  LangString runNormally 1033 "Run ${PRODUCTNAME} normally"
  LangString runNormally 2052 "以普通权限运行 ${PRODUCTNAME}"
  LangString runElevated 1033 "Run ${PRODUCTNAME} as administrator"
  LangString runElevated 2052 "以管理员身份运行 ${PRODUCTNAME}"
  LangString dontRun 1033 "Do not run ${PRODUCTNAME} now"
  LangString dontRun 2052 "暂不运行 ${PRODUCTNAME}"
  LangString elevationFailed 1033 "${PRODUCTNAME} is installed. Administrator launch was cancelled or could not be verified. Check Windows permissions and try again."
  LangString elevationFailed 2052 "${PRODUCTNAME} 已安装。管理员启动已取消或未能确认权限。请检查 Windows 授权后重试。"

  LangString windowUnconfirmed 1033 "Windows accepted the request, but the administrator window did not respond. Check the AutoBackup window title and Settings before retrying."
  LangString windowUnconfirmed 2052 "Windows 已接受启动请求，但未收到管理员窗口确认。请先核对 AutoBackup 窗口标题和设置中的运行权限，再决定是否重试。"
  LangString invalidChoice 1033 "Select a launch option again."
  LangString invalidChoice 2052 "启动选项已变化，请重新选择。"

  ; Remember an explicit selection and show the shield on Finish. Never infer
  ; a normal launch from a lost, stale or inconsistent control state.
  Function AutoBackupSelectLaunch
    Pop $LaunchChoice
    GetDlgItem $0 $HWNDPARENT 1
    ${If} $LaunchChoice == $RunAsAdmin
      SendMessage $0 ${BCM_SETSHIELD} 0 1
    ${Else}
      SendMessage $0 ${BCM_SETSHIELD} 0 0
    ${EndIf}
  FunctionEnd

  Function AutoBackupShowLaunchOptions
    ${If} ${RebootFlag}
      Return
    ${EndIf}
    ${NSD_CreateFirstRadioButton} 120u 110u 195u 12u "$(runNormally)"
    Pop $RunNormal
    ${NSD_CreateAdditionalRadioButton} 120u 130u 195u 12u "$(runElevated)"
    Pop $RunAsAdmin
    ${NSD_CreateAdditionalRadioButton} 120u 150u 195u 12u "$(dontRun)"
    Pop $SkipLaunch
    SetCtlColors $RunNormal "${MUI_TEXTCOLOR}" "${MUI_BGCOLOR}"
    SetCtlColors $RunAsAdmin "${MUI_TEXTCOLOR}" "${MUI_BGCOLOR}"
    SetCtlColors $SkipLaunch "${MUI_TEXTCOLOR}" "${MUI_BGCOLOR}"
    ${NSD_OnClick} $RunNormal AutoBackupSelectLaunch
    ${NSD_OnClick} $RunAsAdmin AutoBackupSelectLaunch
    ${NSD_OnClick} $SkipLaunch AutoBackupSelectLaunch
    ${NSD_Check} $RunNormal
    StrCpy $LaunchChoice $RunNormal
  FunctionEnd

  Function AutoBackupLaunch
    ${If} ${RebootFlag}
      Return
    ${EndIf}
    ${NSD_GetState} $RunNormal $0
    ${NSD_GetState} $RunAsAdmin $1
    ${NSD_GetState} $SkipLaunch $2
    ${If} "$0$1$2" == "001"
    ${AndIf} $LaunchChoice == $SkipLaunch
      Return
    ${ElseIf} "$0$1$2" == "100"
    ${AndIf} $LaunchChoice == $RunNormal
      Call RunMainBinary
      Return
    ${ElseIf} "$0$1$2" != "010"
    ${OrIf} $LaunchChoice != $RunAsAdmin
      MessageBox MB_OK|MB_ICONEXCLAMATION "$(invalidChoice)"
      Abort
    ${EndIf}

    ; Request elevation directly from the interactive installer. The new
    ; process signals only after verifying its own token and main window.
    SetOutPath "$INSTDIR"
    System::Call 'kernel32::GetCurrentProcessId() i.r0'
    System::Call 'kernel32::CreateEventW(p 0, i 1, i 0, w "Local\AutoBackup.Setup.$0") p.r1 ?e'
    Pop $2
    StrCpy $3 "launchFailed"
    ${If} $1 != 0
      ; Never reuse an event that was already present (ERROR_ALREADY_EXISTS).
      ${If} $2 != 183
        ClearErrors
        ExecShell "${AUTOBACKUP_ADMIN_VERB}" "$INSTDIR\${MAINBINARYNAME}.exe" "--require-admin --setup=$0" SW_SHOWNORMAL
        ${IfNot} ${Errors}
          ; NSIS uses a single-threaded COM apartment. Pump its window
          ; messages during WebView startup instead of freezing the installer.
          System::Call 'ole32::CoWaitForMultipleHandles(i 0, i 15000, i 1, *p r1, *i .r4) i.r3'
        ${EndIf}
      ${EndIf}
      System::Call 'kernel32::CloseHandle(p r1)'
    ${EndIf}
    ${If} $3 == "launchFailed"
      MessageBox MB_OK|MB_ICONEXCLAMATION "$(elevationFailed)"
    ${ElseIf} $3 != 0
      MessageBox MB_OK|MB_ICONEXCLAMATION "$(windowUnconfirmed)"
    ${EndIf}
    ClearErrors
  FunctionEnd
!macroend
