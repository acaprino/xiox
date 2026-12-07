# Changelog

One section per release, newest first: `## <version>` and what changed for whoever uses the app. The section of the
version the files hold is the release's notes on GitHub; the pull request into main is refused without it.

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
