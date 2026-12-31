; Use one launch choice on the interactive finish page. Keep Tauri's native
; shortcut checkbox, but remove its independent "Run as user" action.
!macro NSIS_HOOK_PREFINISHPAGE
  !undef MUI_FINISHPAGE_RUN
  !undef MUI_FINISHPAGE_RUN_FUNCTION
  !insertmacro MUI_FINISHPAGE_INTERFACE
  !define MUI_PAGE_CUSTOMFUNCTION_SHOW AutoBackupShowLaunchOptions
  !define MUI_PAGE_CUSTOMFUNCTION_LEAVE AutoBackupLaunch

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
    ${NSD_Check} $RunNormal
  FunctionEnd

  Function AutoBackupLaunch
    ${If} ${RebootFlag}
      Return
    ${EndIf}
    ${NSD_GetState} $SkipLaunch $0
    ${If} $0 == ${BST_CHECKED}
      Return
    ${EndIf}
    ${NSD_GetState} $RunAsAdmin $0
    ${If} $0 == ${BST_CHECKED}
      ; The launcher requests UAC, checks the new process token and exits.
      ; Never wait for the GUI or fall back to RunMainBinary on failure.
      SetOutPath "$INSTDIR"
      ClearErrors
      ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --setup-admin' $0
      ${If} ${Errors}
      ${OrIf} $0 != 0
        MessageBox MB_OK|MB_ICONEXCLAMATION "$(elevationFailed)"
        ClearErrors
      ${EndIf}
      Return
    ${EndIf}
    ${NSD_GetState} $RunNormal $0
    ${If} $0 == ${BST_CHECKED}
      Call RunMainBinary
    ${EndIf}
  FunctionEnd
!macroend
