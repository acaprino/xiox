# Sgombro — rules taken from the original

Sources are function addresses in the original main program (x86 Delphi, image base 0x400000)
read with Ghidra, or UTF-16 string offsets in its monitor program. Nothing here is copied code;
these are the rules the rebuild implements in its own code.

## Finding the program folder
- Order used to derive a program's folder from its uninstall entry: `InstallLocation`, then the
  folder of `DisplayIcon`, then the folder of `UninstallString` — function 0x702b34.
- Uninstall entries are read from `SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall` in
  HKLM and HKCU, both registry views (flag 0x100 = 64-bit view) — 0x702b34, called 4× by 0x703080.

## Safety rules before a deep scan
- Shared folder: if another installed program (different `DisplayName`) has its folder inside
  the same folder, the deep scan stops ("MULTIPLE SOFTWARE IN THE SAME DIRECTORY, POWERSCAN ABORT")
  — 0x703080 / 0x702b34 (`CheckSameLocationSoft`). Rebuild: deep file/name scan is skipped and a
  warning is shown; the program's own uninstall entry is still offered.
- Program still installed after its uninstaller ran → no leftover scan (flag 0xa51514) — 0x703080.
- Removable drives are kept out of the scan when the scan level is below 2 (WMI
  `Win32_DiskDrive` "Removable Media") — 0x5786e8. Rebuild: always skipped.
- Protected registry class names never removed: directory, drive, lnkfile, internetshortcut,
  exefile, dllfile, ocxfile, giffile, icofile, jpegfile, Paint.Picture, pngfile,
  TIFImage.Document, wmffile — 0x70b790.
- Protected names never used as a match: classes, clients, intel, imgBurn, caphyou,
  Wow6432Node, Microsoft — 0x70ba30.

## Name keys used for matching
- Publisher is normalised: trim, remove "Inc.", "Co.,Ltd.", "Software GmbH", trim — 0x70b010.
- Product folder name derived from the display name (global 0xa51474, which is compared with
  `DisplayName` in 0x702b34): "Microsoft 365" kept as is; otherwise cleaned by four helpers
  (0x70a8b8, 0x70a6e8, 0x70a964, 0x70a770, not read) and rejected when it equals "Microsoft" or
  "Windows" or is 3 characters or shorter — 0x70aad8. Rebuild: the same rejection applies to every
  name variant; the cleaning itself (version/bitness removal) is **estimated**.
- Publisher folders containing "Microsoft" are never used — **estimated** (safety choice).
- Folder matches are exact names, not fuzzy — 0x717d3c (`ScanAppProgData`):
  `<base>\<publisher>`, `<base>\<product>`, `<base>\<publisher>\<product>`,
  `<base>\<last part of install folder>`.
- Which product-name variants are tried (DisplayName, DisplayName without version, uninstall key
  name, install folder name) — **estimated** (globals 0xa5147c / 0xa51480 not traced).
- A matched folder is checked by 0x7176c4: it lists the folder and gives up after 101 entries
  (0x65). Rebuild: a name-matched folder with more than 100 entries is listed but left unticked.

## Where leftovers are searched (order from 0x716370 and the scan log strings)
- Files: Roaming, Default-user Roaming, Local, Local\Programs, LocalLow, ProgramData, Local Temp
  (0x717d3c ×7); user `.name` folders (0x71a070 `ScanUserDotSoftName`); Windows\Prefetch
  (0x71852c `ScanFileIndDir`); shortcuts in Start Menu (user + common), Quick Launch, Desktop (user + common)
  (0x719110 `ScanShortCut`, called 5×); Windows Installer folders (0x718b48 `ScanInstaller`); scheduled task XML files
  whose `Actions/Command` points into the program (0x719640 `ScanTasks`, strings 0x719fc4/0x719ff8).
- Registry (scan step names at 0x705028–0x705398, 0x71233c–0x71249c, 0x7147f8–0x7149f4):
  SharedDLLs, firewall rules, Run, App Paths, Software by name, Control Panel Cpls, services,
  Uninstall, Installer\Folders, Tracing (`<exe>_RASAPI32`, `<exe>_RASMANCS`), MUICache,
  Compatibility Assistant Store/Persisted, Classes CLSID, TypeLib, shell extensions.
- Uninstall log scan of items recorded at install time ("logged items") — 0x71c9f4 `Begin LogScan`.

## Install monitor (original: UninstallMonitor.exe + kernel filter drivers)
- The original records file/registry/process events with IUFileFilter.sys, IURegistryFilter.sys,
  IUProcessFilter.sys. Rebuild: no drivers; a rolling before/after snapshot diff instead
  (**estimated** equivalent).
- Monitoring stops after 1 hour ("Install Monitor OverTime 1H") — UninstallMonitor.exe string at
  file offset 0x1b812c.
- Processes ignored as installers (UninstallMonitor.exe strings 0x1c69a8–0x1c6b2c and 0x1b554c–0x1b56fc):
  explorer, browsers (iexplore, opera, safari, chrome, firefox, MicrosoftEdge, msedge), svchost,
  services, cmd, taskeng, consent.
- Installer recognised by `setup.exe`, msiexec `/i` (strings 0x1b2f90, 0x1b5e70).
- A log stores: name, date, version, publisher, location, duration, package, registry entries,
  files, scheduled tasks, services, DLL registrations, startup items (language file section
  `IUInstallMonitorLogFrm_M`).

## Options (defaults estimated unless noted)
- Create a restore point before uninstall: off (estimated).
- Remove residual files automatically: off; delete to Recycle Bin: on (estimated).
- "Recently installed" window: 10 days (string "No programs installed in the past 10 days").
- "Large program" threshold: 500 MB (estimated).
- Low system-disk warning below 10% (settings string).
