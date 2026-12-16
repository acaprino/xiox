# Xiox cleanup review implementation plan

**Goal** — Recover useful cleanup candidates, distinguish recycled space from reclaimed space and protect elevated work.

**Architecture** — Keep the existing preview, confirmation, identity recheck and deletion stages. Reuse the protected work directory, bounded command runner, native item and embedded rule registries, and the existing Imago/Sigrid status and detail fields.

**Tech stack** — Windows, Rust, CleanerML, Tauri 2 and Inno Setup.

**Spec** — The owner's five reports of 16 December, particularly §6 of `rapporto-xiox.md`. Baseline `b6b01f2`. The two inventories describe options. They do not authorize running cleanup on this PC.

## Global constraints

- Work on develop. Compile, lint and run tests only in GitHub Actions. No new Verify jobs.
- Keep process snapshot failure conservative. Preserve identity, protected paths, local disk, exclusion, no-link and idle-file checks through deletion.
- No changes to the shell or drawing primitives. Preserve the default Recycle Bin and permanent Git worktree handling.
- No real data, real session measurements or destructive smoke tests. Unknown size is not a measured saving.

## Verification and corrections

The release requests elevation and the per-user installer and DiskPart script use weaker locations. The cleanup guard allows a parent resolution error. The INF target cannot pass the Windows subtree guard. Remove the target and keep that guard. The two preview deletion paths both use the idle-file check. The claim that rules already allow active writers is incorrect.

The process parser loses scope and the snapshot spans users. Process presence blocks selection and cleanup, but a read-only rule analysis can still measure a blocked item. An unreadable root loses its error, previews retain counts alone and the elevated view hides skipped directories. Both the confirmation and the detailed report already name the Recycle Bin. The status shows only reclaimed bytes.

The four browser caches have generic discovery and optional downloaded coverage. Embedded rules can offer narrower choices offline. The Windows catalogue includes actions that delete recovery data or change persistent system configuration. None belongs in automatic cleanup.

## Review focus

1. A previously existing script and an unresolved parent must fail closed (task 1).
2. An unknown process owner and an active sensitive option must remain blocked (task 2).
3. Recycled-only results and an inaccessible target under elevation must be unambiguous (task 3).
4. Parallel processing must keep per-file preview indices and cancelled jobs must stop (task 4).
5. Browser data outside the cache and unconfirmed maintenance must stay untouched (task 5).

### Task 1 — Privileged writes and subprocesses

- [ ] Cover exclusive script creation, UTF-16 errors and failed parent checks in `crates/xiox-core/src/wsl.rs` and `crates/xiox-cleaner/src/guard.rs`.
- [ ] Use `regbackup::admin_work_dir() -> Result<PathBuf, String>` and the bounded runner in `crates/xiox-mukade/src/{lib,bounded}.rs`. Harden `.github/scripts/installer.iss` without changing the portable archive.
- [ ] Check Windows compilation in Verify and the Windows fixtures and installer in release CI.

### Task 2 — Process scope

- [ ] Cover a different SID, unavailable snapshot, and protected and disposable options in `crates/xiox-core/src/rules.rs` and `crates/xiox-rules/src/cleanerml.rs`.
- [ ] Preserve the scope of each running condition from XML through `Processes::blocked`. Limit only independent options under `cleaners/`. Keep working state, models and running tools protected.
- [ ] Check embedded parsing, option gates, native and automatic cleanup in Windows CI.

### Task 3 — Explain the outcome

- [ ] Cover refused roots, identity drift and mixed results in `crates/xiox-core/src/{cleaner.rs,cleanup/verified.rs,dev/intent_tests.rs}`.
- [ ] Pass bounded reasons to `cleanup/view.rs` and `rules.rs`. Keep `dev/mod.rs` and `dev/view.rs` consistent with actual plan mode and report counters. Keep diagnostics local and bounded.
- [ ] Check UI contracts in Verify and view fixtures in release CI.

### Task 4 — Reduce repeated work

- [ ] Cover stable ordering and cancellation in `crates/xiox-cleaner/src/parallel.rs` and rule matching in `crates/xiox-rules/src/collect.rs`.
- [ ] Use existing bounded workers for independent preparation and verified rule files, avoid empty exclusion work and repeated pattern allocations, and reduce repeated I/O without trusting stale metadata.
- [ ] Check hard links, sparse allocation, locked files and cancellation in CI. Do not infer measured speedups from a source change.

### Task 5 — Expand coverage

- [ ] Cover offline profile cache boundaries in `crates/xiox-rules/src/embedded.rs` and preview-only maintenance in `crates/xiox-core/src/native.rs` and its providers.
- [ ] Register opt-in, cache-only rules and supported Windows maintenance with direct system tools, explicit warnings and no automatic execution.
- [ ] Check registry, preview and selection invariants in Windows CI. Do not run maintenance locally.

## Performance evidence boundary

The 18 recommendations in `perf-review.md` are estimates. Prioritize eliminating unnecessary work and bounded scheduling (2–4, 10–12). Treat allocation and hard-link accounting, disposition semantics and a shared MFT/USN cache (1, 5–6) as correctness-sensitive. Cancellation, drive traversal, Git queries, history ordering, Recycle Bin latency, view events, device-specific workers, index memory and bulk recycling (7–9, 13–18) each need an independent invariant or measurement. Preserve exact outcomes when an optimization cannot be justified.

## Reference decisions

- [Windows servicing](https://learn.microsoft.com/windows-hardware/manufacture/desktop/clean-up-the-winsxs-folder) supports component cleanup without resetting the update baseline.
- [Inno Setup privileges](https://jrsoftware.org/ishelp/topic_setup_privilegesrequired.htm) govern the installation scope. Previously installed copies and portable copies are separate from new machine installs.
- [Docker pruning](https://docs.docker.com/reference/cli/docker/system/prune/) and [shadow removal](https://learn.microsoft.com/windows-server/administration/windows-commands/vssadmin-delete-shadows) can discard stopped workloads or recovery copies. Require a deliberate separate decision for such data.
