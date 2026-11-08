@echo off
rem Started by the button on the settings page; writes the settings it was given next to itself.
(
  echo shout=%OXELIS_SETTING_SHOUT%
  echo lang=%OXELIS_SETTING_LANG%
) > last-run.txt
start "" notepad last-run.txt
