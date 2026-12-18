# Oxelis plugin guide

**English** · [简体中文](plugins.md)

Try a settings page or a new accent color with one text file. Both examples run locally without scripts, network access or the separate plugin manager. Neither reads captures. They only appear in the installed list after you install them.

## Install an example

1. Choose an example below. Create a folder with the indicated name. Open the linked source file on GitHub and use **Download raw file** to save it inside that folder.
2. In Windows File Explorer, show file extensions. Compress the folder into a ZIP archive, then rename the final `.zip` extension to `.oxplugin`. Package each example separately.
3. Double-click the Oxelis tray icon and open **Settings → Plugins** (called **Extensions** in some builds). Enable plugins, then drop the package onto the window or use **Choose file**.
4. New plugins start disabled. Turn on the example under **Installed**. To restore the previous behavior, turn it off. Uninstalling also removes its saved preferences.

The archive should contain one directory level, for example `capture-checklist/page.txt`. If installation fails, check for an extra folder or a filename such as `page.txt.txt`. Reinstalling under the same folder name updates the plugin and preserves its settings and enabled state.

## Example 1 · A capture checklist

Save [page.txt](examples/capture-checklist/page.txt) in a folder named `capture-checklist`. After enabling the plugin, open **截屏清单** (Capture checklist) in the settings sidebar. Toggle the privacy check and choose **教程** (Tutorial). Close and reopen settings to verify that both choices persist.

The labels in this example are Chinese. To customize them, edit the UTF-8 file before packaging. Each line describes one element, with fields separated by `|`. The `page` line names the page. The `toggle` and `choice` lines create a switch and an option group. When translating the choices, keep the default value in the comma-separated list. The checklist records your choices. It does not redact images or block sharing.

## Example 2 · A pine-green theme

Save [theme.txt](examples/pine-theme/theme.txt) in a folder named `pine-theme`. Enable **pine-theme** and reopen settings to see the new switch and selection colors. The theme affects the settings window only.

Change `light.accent` and `dark.accent` to customize each mode's accent color. The corresponding `on_accent` sets the foreground color on that accent. Adjust `radius` to change card corners.

## Other plugin types

| Goal | Files | How it works |
| --- | --- | --- |
| Customize settings | `page.txt` or `theme.txt` | Install locally as described above. |
| Process a selection with a local program | `plugin.txt` and a program | A toolbar action passes PNG data to standard input and displays the text output. |
| Add JavaScript features | `manifest.json` and an entry script | Use the separate [plugin manager and catalog](https://github.com/noctide/oxelis-meadow) and review the requested permissions. |

Plugins containing programs or scripts may access captures or local data. Check the source and permissions before installing them.
