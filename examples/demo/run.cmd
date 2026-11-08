@echo off
rem The picture arrives on stdin as PNG (ignored here); the settings come as OXELIS_SETTING_<KEY>.
if "%OXELIS_SETTING_SHOUT%"=="on" (
  echo HELLO FROM THE DEMO EXTENSION
) else (
  echo Hello from the demo extension
)
echo language: %OXELIS_SETTING_LANG%
echo plugin api: %OXELIS_PLUGIN_API%
