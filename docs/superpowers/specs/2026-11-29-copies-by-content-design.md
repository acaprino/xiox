# Copies told by what they hold

**Why.** `Copies` listed every folder named `<project>-something`: `phazly-ads` (ads, beside the app `phazly`) and
`daodan-cases` (clones of other repositories) were shown as copies. The name is no evidence.

**What.** In the desktop, `Copies` lists repositories that are the same (first commit or `origin`, as before) and folders
without git whose files are in a project's history. A name alone lists nothing. The percentage asked for is the
person's: `Options`, 80 by default, from 30 to 100; changing it changes the list at once, without another analysis.

## How a folder is compared

1. **Candidates**: the folders beside the projects that are no repository, whatever their name; never one that holds a
   project, a system or cloud folder, a link, or a standard folder of the profile.
2. **Sample**: the 128 files of 64 B to 1 MB with the smallest hash of their relative path (uniform, and the same at
   every analysis). Dependencies, build output, nested repositories and online-only files are not read. Under 8 files
   nothing is said.
3. **Names**: each file's git blob name (SHA-1), as it is and with Unix line ends.
4. **Question**: `git cat-file --batch-check` says which of them each project's object database holds, so old versions,
   moved and renamed files count. One git call per project for all the folders. Never over the network: a partial clone
   is not asked.
5. **Verdict**: the project that holds most of the sample; listed when its share is at least the chosen one.

Each phase has its own time limit; what was not compared is said in `Warnings`.

## Approaches

- Name plus a threshold on identical files of the working tree: misses old versions (`supads-work-0.3.5`: 0 % at the
  same path).
- MinHash or FracMinHash sketches (existing crates): estimate a similarity, while git answers exactly for each file.
- **Git's object database as the memory of every version (chosen).**

## Measured (2026-11-29, a throwaway prototype, read only)

- 19 folders without git beside 60 projects: `supads-work-0.3.5` 98 %, every other at most 5.5 %; 5.4 s in all with 48
  files per folder.
- Every project against every other (3,481 pairs): at most 58 % (a project that holds pieces of another).
- Seven old versions written to disk with other names, Windows line ends and 20 % of the files edited: 75 % to 94 %, so
  five of them are below 80 %: lower the percentage to see copies that were worked on.

## Not changed, not done

- The command line: its `named` category is declared as by name only and also lists the test folders of a project; it
  is removed only by path and with its own confirmation.
- Copies without git elsewhere on the PC: to be measured first.
- A project without git has no history: its copies are not found. Nothing is cleaned from `Copies`.
