# Changelog

One section per release, newest first: `## <version>` and what changed for whoever uses the app. The section of the
version the files hold is the release's notes on GitHub; the pull request into main is refused without it.

## 0.11.1

- Updated the desktop window and controls to Sigrid 0.0.87.

## 0.11.0

- Developers can find working folders without Git. The portable Windows package includes EmbeddingGemma 2 for discovery and offers DiskSage for reviewing possible leftovers in Cleanup.
- Extract the entire ZIP and run Xiox normally to use the offline models. Both stay off when Xiox runs as administrator.
- Cleanup can analyze and clean selected items in one action. Confirmation dialogs identify selected copies that will be left out.
- Updated the desktop window and controls to Sigrid 0.0.83.

## 0.10.0

- **Programs** shows each desktop program or Store app with its own icon when available. A package icon fills in when Windows has no usable image.
- **Uninstalling** now finds more app data, settings, caches and crash dumps. Xiox selects data it can match to the app, excludes shared folders and leaves uncertain items for you to select individually. The confirmation lists every selected path.
- **Cleanup results in Programs** separate permanent deletions, files sent to the Recycle Bin and removals waiting for a restart. Expand a group to see the paths. Skipped items and failures each include a reason.
- **Sentinel** watches for installers while it scans and checks Windows for newly registered programs. Recording is on by default while Xiox is in the tray. Your saved choice is preserved. Turn it off in **Settings → Sentinel → Record installations**. Review changes in **Programs → Recorded installs**. Other apps can create files between scans, especially during simultaneous installations.
- **Developers** starts with nothing selected. Selecting a project includes its reinstallable dependencies and leaves nested projects independent. The confirmation shows the exact paths you chose.
- **Registry** rechecks entries before applying repairs, keeps uncertain associations and verifies backup exports. **Cleanup** finds more caches and rotated logs across drives and retries files that were briefly locked.

## 0.9.0

- **Only the list over the list.** The notes a section showed above its list (warnings, limits, timings) are now in a panel at the side: **Notices** in the header says how many there are and opens them (key `n`). In Cleanup they no longer take half of the window.
- **Cleanup can be filtered by drive.** A drive picker beside the search narrows the **All drives** folders to one drive. It appears when the folders found are on more than one drive; a folder ticked on another drive stays ticked.
- The window and its frame now come from Sigrid's own desktop shell, at Sigrid 0.0.58.

## 0.8.1

- **Cleanup → Analyze** is faster: it checks the categories, the rules and the files it finds side by side instead of one at a time. What it finds and what Clean deletes do not change.

## 0.8.0

- **Cleanup, Developers and Programs delete for good.** Cleanup no longer moves old Codex releases, pnpm stores, orphaned Claude Code plugin versions or marketplace clones to the Recycle Bin: they are deleted permanently and counted as space freed. Developers' **Deletion** now starts on **Permanently** and Programs' **Move files to the Recycle Bin** starts off; both remain options, and a Developers choice you already saved is kept.
- The Cleanup report lists the files that could not be removed right under its warning, before the categories.
- **Codex** running in the background no longer blocks every Codex cleanup option: its cache, logs and archived sessions can be cleaned while it runs, and an old Codex release is skipped only while a process runs from inside it.
- Cleanup as administrator protects shared and system targets, can be cancelled during analysis, and keeps Windows maintenance apart from the space it measured. Each Windows account keeps its own preferences.

## 0.7.0

- **Cleanup** now finds older Codex releases and pnpm stores in Local AppData, your profile and the roots of local drives. It keeps active Codex versions and moves each verified pair of pnpm package files and indexes to the Recycle Bin together. Project folders stay in place.
- Choose individual **Rust toolchains** for removal. Xiox checks the default toolchain, overrides and pins in known projects again before uninstalling. Projects outside the configured folders and the last Developers scan may still need to download a toolchain again.
- **Cleanup** shows how much space it found, how much is available and why some files are blocked. Changing the temporary file age filter requires a fresh analysis. Cleanup skips new or changed files in the scanned caches and leaves Chrome’s offline site data alone.
- **Storage** includes verified matches from **All drives** in folder previews and flags partial measurements. Files beyond the verification limit remain visible but cannot be selected.
- Cancelling a scan now interrupts the NTFS index read and the temporary folder search. Large directories are read in smaller batches, and the reported scan time includes the wait for the disk index.

## 0.6.0

- New **Programs** section: uninstall desktop programs and Microsoft Store apps completely. Xiox runs the program's own uninstaller (quietly, if you choose), or removes the Store app for your account, then lists what it left behind: files and folders, registry keys and values, services and scheduled tasks. You review the list and choose what goes. Leftovers are backed up first and files go to the Recycle Bin, both on by default. **Remove without uninstaller** handles a program whose uninstaller is missing or broken.
- Turn on **Settings → Sentinel → Record installations** to have the tray icon record what each new installation creates. Later, **Programs → Recorded installs** removes everything that installation left, even after the program itself is gone.
- The desktop guide now covers Storage and Programs and is up to date with the current window, keys and settings.

## 0.5.1

- Updated the desktop app to Imago 0.0.5 and Sigrid 0.0.25, adding animation and sound controls in Settings.

## 0.5.0

- **Cleanup → Analyze** now runs both the built-in catalog and the full-disk scan in one pass, replacing the separate **Find files on all drives** button. Extra files discovered across local fixed drives appear under the **All drives** category in Cleanup, deduplicated from items already covered by built-in categories and rules.
- Choose what the full-disk scan looks for in **Cleanup → Options**: toggle **Scan all drives for extra files** and pick any combination of temporary files (`.tmp`, `.temp`), logs and diagnostics (`.log`, `.dmp`, `.etl`), generated caches (GPU, shader, code cache, npm), or review-only folders (backups, sessions, offline web data — off by default). Your choices are remembered across restarts.
- Discovered folders start unticked at the Caution level, stay excluded from Select all, automatic cleaning, and "Don't ask again", and always list their individual file paths first in the confirmation dialog (paginated in batches of 50). Selected folders remain visible when clearing Search, and the cleanup report summarizes failures beyond the first 50 files.

## 0.4.0

- Use **Cleanup → Find files on all drives** to discover logs, temporary files, crash dumps, and caches across local fixed drives, including paths outside the built-in cleanup list. Results show the folder, file count, and size.
- Review individual file paths before choosing what to delete. Backups, Antigravity conversations, and unrecognized cache contents are shown for review only. Cleanup skips files that changed or became busy after the scan.

## 0.3.0

- Browse folders directly in Storage results, expand subfolders in place, and open a folder in Explorer or add it to Developers.
- Filter Storage and Developers by drive letter or name. Developers cleanup uses the drive shown when you start it.
- Storage reports disk usage more accurately for sparse files and keeps locked system files visible.
- Cleanup remembers selected items while their apps are open and shows any warnings before you confirm. On your first cleanup after updating, tick "Don't ask again for these items" to include items that were previously blocked. Xiox also explains how to unlock Claude Code cleanup when Claude in Chrome is running.
- Cleanup reports keep skipped and failed items readable in narrow windows. Developer options show how to correct invalid numeric values, and Settings has sidebar shortcuts to each section.

## 0.2.0

- The cleanup confirmation in Cleanup and Developers has a "Don't ask again for these items" option. The next cleanup skips the confirmation only when every selected item was confirmed before. Any newly selected item still asks.
- Settings has a Confirmations section that shows how many items are remembered. Use Restore confirmations to see the confirmation before every cleanup again.

## 0.1.0

- Cleanup can send orphaned Claude Code plugin versions and downloaded marketplace clones to the Recycle Bin after you review the analysis and close Claude Code.
- Cleanup can remove regenerable Python bytecode from supported local installations and tools after you review the analysis.
- Scheduled cleaning uses the saved selections in Cleanup. Open an item's details to see whether it can run automatically. If you had a schedule before upgrading, re-enable it in Settings to use your current selection. Your previous frequency is retained.
- Scheduled cleaning preserves items that require confirmation and files owned by running apps. It uses Windows' known folders and rechecks file dates at deletion time. Re-enabling a schedule starts a one-hour delay before the first cleanup.

## 0.0.1

- The numbering starts again from 0.0.1: the earlier releases (1.x) were withdrawn and their downloads are gone.
