<div lang="en-GB">

# Monitor Switcher 1.1.1

Monitor profiles and display controls for Windows 10 and Windows 11 (x64).

## Download and run

Download **MonitorSwitcher.exe**, save it in a permanent folder and open it.
No installer, .NET runtime, WebView2 or NirSoft monitor tool is required.
The icon, fallback fonts, application runtime and licence texts are embedded.
The app uses Segoe UI when available. Windows supplies the system libraries and
graphics driver.

If an older version is running, choose **Exit** from its notification-area menu
before replacing it. Compatible profiles and preferences are retained locally
in `%APPDATA%\WorkMonitorSwitcher`.

## What's new

- The monitor diagram uses saved names or model names, so temporary Windows
  display source numbers no longer appear as monitor names after reconnection.
  Those IDs remain available under expanded monitor information.
- The diagram scales with each monitor's desktop dimensions and orientation.
  Monitor cards support drag handles and up/down buttons, and reflow into columns
  as monitors are added. The window fits its contents within the screen.
- Monitor detection now uses Windows display-change notifications when
  available, rather than frequent background scans. Full route searches are
  reserved for explicit display changes.
- Updated the tabs, buttons, dropdowns and monitor details, and added an
  animated pixel hippo to the footer. The animation is always enabled and
  includes cartoon smoking and drug-use references.

Windows Display Settings remains authoritative for arrangement, orientation and
resolution. Profiles select enabled monitors and optionally a main display;
they do not restore a stale saved arrangement. Unsafe overlapping or disconnected
layouts are rejected rather than silently repositioning displays. If rollback
cannot be verified, further display changes are locked until Windows Display
Settings has been checked and the app restarted.

Older version 1 settings are read without being overwritten on launch. Saving
changes writes version 2 settings. Rolling back to a version 1-only app also
requires a compatible local settings backup.

## Important

This executable is **not Authenticode-signed**. Windows SmartScreen may show an
unknown publisher or unrecognised app warning. Use the official release download
and compare its SHA-256 with **SHA256SUMS.txt**. No security settings are changed
by the app or need to be disabled.

Extended desktops are supported; mirrored/duplicated displays are not. A profile
containing a physically disconnected monitor fails safely rather than disabling
the remaining displays. Switching and physical reconnection remain dependent on
Windows and the graphics driver. No automatic update downloader is included.

Automated tests do not change displays; physical switching, reconnection, display
wake and graphics-driver behaviour require hardware validation.

</div>
