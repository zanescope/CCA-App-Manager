;; SPDX-License-Identifier: AGPL-3.0-only
!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
    ; Let the user cancel before withdrawing anything. The standard check
    ; runs once more after the hook and before the binary is removed.
    !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
    ${If} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
      Push $R9
      ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --cca-withdraw-import-registration' $R9
      DetailPrint "CCA-App-Manager protocol cleanup returned $R9"
      Pop $R9
    ${EndIf}
  ${EndIf}
!macroend
