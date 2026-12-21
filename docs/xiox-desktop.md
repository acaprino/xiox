# Xiox: the desktop app

Xiox is a Windows cleaner for people who code. The desktop app (`xiox-ui.exe`) is one window
with five sections: **Cleanup** (temporary files, caches, browser data, logs), **Registry**
(entries that point to files or programs that no longer exist), **Developers** (build folders,
git worktrees and archived coding-agent sessions of every project on the PC), **Storage** (where
the space of each drive goes) and **Programs** (desktop programs and Store apps, removed with
everything they leave behind). A sixth view, **Settings**, holds the look, the confirmations, the tray and
the version.

It proposes, you choose. Every section lists what it found with a level and a reason, some
entries are blocked and cannot be removed at all, and nothing happens until you press a
button and answer a confirmation. The window only draws and sends your clicks and keys; every
decision about what may be removed is made by the same engine that the command line (`xiox`)
uses.

- [Starting it](#starting-it)
- [The window](#the-window)
- [Cleanup](#cleanup)
- [Registry](#registry)
- [Developers](#developers)
- [Storage](#storage)
- [Programs](#programs)
- [Levels and blocked entries](#levels-and-blocked-entries)
- [Confirmations, cancel and the report](#confirmations-cancel-and-the-report)
- [Safety](#safety)
- [Keyboard](#keyboard)
- [Settings](#settings)
- [Where things are stored](#where-things-are-stored)
- [Troubleshooting](#troubleshooting)
- [The command line and the observer](#the-command-line-and-the-observer)

## Starting it

**Portable ZIP.** Extract the whole Xiox folder from `Xiox-<version>-windows-x64.zip` and open
`xiox-ui.exe` normally. Keep `models` and `runtime` beside the program when moving it. Developers
uses EmbeddingGemma 2 automatically for similar working folders. In Cleanup, turn on
**Find potential junk with DiskSage** in the drive scan options. Both run locally on the CPU.
Their suggestions are for review only. The first saved results create a `cache` folder beside the
program. You can leave that folder behind when moving to another PC.

**Administrator rights.** The installer `Xiox-<version>-setup.exe` puts Xiox under Program Files.
The installed app requests elevation at startup. To clean protected folders or fix `HKLM` keys
with the portable copy, close the window and choose **Run as administrator**. The app skips
both models while elevated. To use them again, close the window and open the portable copy
normally. The status row shows `administrator` or `standard user`.

**One window at a time.** Starting the app a second time does not open another window: it
brings the first one to the front (and restores it if it was minimized) and exits.

**The tray.** Closing the window closes it and leaves an icon by the clock, held by a small second
program, `xiox-sentinel.exe`, which has no window and no administrator rights. A click on the icon
brings the open window forward, or starts Xiox again (Windows asks for the administrator, as at any
start); its menu has `Open Xiox`, `Pause watching` (while `Watch for growth` is on, see below) and `Quit` (the icon
is then gone until Xiox is opened again). `Settings` → `Sentinel` has `Keep Xiox in the tray`
(on by default; off, closing the window leaves nothing running) and `Start with Windows` (off by
default: the icon appears at sign-in, with no prompt). The portable copy and an installed one each
have their own; a window started with `--only-root`, or with another account's administrator
password typed at the prompt, never touches the tray.

**Watching for growth** (`Settings` → `Sentinel` → `Watch for growth`, off by default). While the icon
is there, the tray program looks at the fixed disks every five minutes and notifies when one has less
free than the smaller of 20 GB and a tenth of its size, or 10 GB more occupied within a day. It also checks, one at a
time and at most once an hour each, the git repositories used in the last week (the folders of the
agents' sessions, and Developers' extra folders when their search is on), and notifies when one grew
by 2 GB or got more than three new worktrees. It never removes anything. `Pause watching` in the
icon's menu stops it until the next start. What it remembers, with the last 50 notices (`Recent
alerts` in the same place), is `sentinel.json` beside the program.

**Recording installations** is on by default while Sentinel is in the tray. An existing choice in
`Settings` → `Sentinel` → `Record installations` is preserved. You can turn recording off there or use
`Pause watching` in the tray menu to interrupt recording until you resume it.

Sentinel checks for new processes twice a second, even while scanning the disk. It recognizes setup names,
interactive Windows Installer processes and installer descriptions in local executable files. When it sees
an installer start, it sends a notification. It also checks Windows' program list every 15 seconds to catch
installations it missed. Once the installation settles, Sentinel compares the program folders, `ProgramData`,
`AppData`, desktops, Start menu, services, tasks and selected registry locations with its last snapshot.
It saves new entries in `%LOCALAPPDATA%\Xiox\uninstall\logs` and sends a second notification.

The comparison only covers new entries in the monitored locations. It can miss changes during the first
scan and can include unrelated changes made between scans. Simultaneous installations can share one record.
Temporary files, common caches and Xiox's own data are excluded. Review each record in [Programs](#programs).

**Cleaning automatically** (same place, `Clean automatically`, off by default).
Every day, week (default) or month the tray program reads the saved Cleanup selection. It permanently deletes
eligible files within your profile that were neither changed nor created within a day. The automatic job skips
the Recycle Bin, operations requiring administrator rights, entries with warnings, cookies, passwords, histories,
forms, sessions, recent files, Winapp2 rules and registry actions. The temporary
folder is the one Windows gives your account, whatever `TEMP` a terminal or a script has set. An entry whose program runs waits for next time; nothing is cleaned
while a Xiox window is open, in the first ten minutes after sign-in, or while a game, a full-screen program or
a presentation has the screen: the cleaning then waits for it to end. When the disk of your profile is nearly
full (the level the `Disk almost full` alert warns at), a weekly or monthly schedule is brought forward to once a day, and
the notification says so. The first cleaning comes an
hour after it is switched on, and each one says what it freed in a notification and in `Recent alerts`.
An upgrade from the separate checklist keeps the frequency and pauses the old schedule. Switch on
`Clean automatically` to use the selection in Cleanup.

**The window remembers where it was.** Its size, position and whether it was maximized are
saved when you close it and restored at the next start. If the saved place no longer fits your
screens (a monitor was unplugged), the window is brought back inside the screens there are now. The
smallest size is 500 x 540 pixels. The window is dark until you choose light, and its title bar is Xiox's own
(see [The window](#the-window)).

**`--only-root <folder>`.** An optional argument that restricts the Developers section to one
folder. In this mode nothing is read from or written to `pref.json`: the Developers options, the
Cleanup choices and the confirmations you skip stay in memory, the window's place, theme and glass are not
kept, and the Winapp2 rules are neither loaded nor downloaded. The argument needs a folder: without one
the app prints a message and exits with code 2, instead of falling back to your real profile.

At start the app also loads the cleaning rules (and updates Winapp2 in the background, see
[Settings](#settings)) and removes the leftovers of a free-space wipe that a power cut or a crash
interrupted (see [Cleanup](#cleanup)). A window started with `--only-root` does neither.

## The window

The window is Sigrid's desktop shell (`@acaprino/sigrid/shell`, on Sigrid's parts), with Xiox's own screens in it: the amber of Xiox is its only
accent, the views are tabs in the title bar and the buttons of the view are under the content. The title bar is the shell's: drag it
to move the window, double-click it to maximize, use its minimize, maximize and close buttons (hovering maximize offers the Windows
11 snap layouts), the switch of light and dark, and `Commands` (`Ctrl`+`K`). The window is opaque, in the ground of the look, until
you choose **glass** (Windows' acrylic behind the page) in [Settings](#settings) or with the command `Glass` of the palette: it
changes at once, with no restart, and the next start opens as you left it. A browser has no glass. Everything else (the lists, the
boxes, the keys, what each button does) is the same either way.

```text
┌─────────────────────────────────────────────────────────────────────────────────────────┐
│ XIOX  CLEANUP  REGISTRY  DEVELOPERS  STORAGE  PROGRAMS  SETTINGS     ☀  Commands Ctrl K │  title bar: the views as tabs
├────────────┬────────────────────────────────────────────────────────────────────────────┤
│ Categories │ ANALYSIS DONE 13.48 GB to delete (46,999 files)  administrator · RAM 32 GB │  status row
│ System     │ Cleaning…  ████████░░░░ 64%  Windows temporary files                       │  status row while a job runs
│ Explorer   │ title ......................................  Details i  Map m  Options o  │
│ …          │ Xiox is cleaning the profile of “…”, not that of “…” …                     │  profile strip (when it applies)
│            │ ☐  ITEM ▲              LEVEL          FILES          SIZE ▼                │  list
│            │ ☑  SYSTEM                              30,389       11.29 GB               │
│            │   ☑ Windows temporary files            18,204        4.10 GB               │
│            │                                            │ Details (on request)          │  inspector
│            │                                  [ Analyze ] [ Clean 8 items ]             │  buttons
│            │ ↑↓ move · space tick · s order · a analyze · ↵ clean                       │  footer
└────────────┴────────────────────────────────────────────────────────────────────────────┘
```

The title bar's mark is the initial of the name on the amber of Xiox, and the executables' icons are the same mark. Open the window
menu (`Alt`+`Space`) for `Reload interface`, which reloads the page when it hangs. A window narrower than 860 px puts the views in a
row under the bar, and a sidebar narrower than its place folds into a drawer or a rail; nothing runs off the page from 340 px.

**Title bar and buttons.** The Xiox wordmark, the views (`Cleanup`, `Registry`, `Developers`, `Storage`, `Programs`, `Settings`, each also a command of the palette) and `Commands`. The buttons
of the open section (`Analyze`, `Clean 8 items`, `Find issues`, `Open in Explorer`, `Uninstall`, ...) sit under the list,
the main one last, except in Programs, where a second button can follow it (`Remove without uninstaller`,
`Forget this install`, `Keep them`). Storage keeps `Add to Developers`, `Up one level` and `Browse all folders` above its
list. The accent colour marks the one to press next, and never a greyed-out one: before an analysis it is
`Analyze` (`Find issues` in Registry, `Find programs` in Programs), and again when an analysis found nothing; once something is found the main one,
when it can be pressed; none while a job runs. A small key next to a
label says which key presses it. A button that cannot be used right now is greyed out; the chapters
below say when. A reason a button is greyed out is its hint.

**Status row.** On the left a badge (`Ready`, `Analyzing`, `Analysis done`, `Cleaning`,
`Cleanup done`, ...) and a sentence with the figures (`13.48 GB to delete (46,999 files)`,
`40 issues found · 2 selected`). On the right who you are running as, `administrator` or
`standard user`, and the PC's total memory (`RAM 32 GB`).

**Progress bar.** While a job runs (an analysis, a scan, a cleaning, an uninstall) the status row shows, in place of
its sentence, what the job is doing: its label, a bar with a percentage and the item it is on. It does not animate by itself.

**Profile strip.** Shown only when it applies: *Xiox is cleaning the profile of “A”, not that of
“B”, who opened this Windows session.* It appears when the program runs under a different account
from the one that opened the Windows session, typically because the administrator prompt was
approved with another administrator's password. "Your" Temp folder, browser data and the other
per-user locations are then those of account A, not of the person sitting at the screen. Close
the app and start it again from the right account if that is not what you want.

**Views.** `Cleanup`, `Registry`, `Developers`, `Storage`, `Programs` and `Settings`: tabs in the title bar, with a line under the open one. Each is also a
command of the palette (`Go to Cleanup`, ...).

**Categories bar (the sidebar).** Its heading names what it lists, with their count. In Cleanup,
Developers and Programs it is `Categories`: the categories of the open section, each with its
item count and, after an analysis, its size (`System`, `Explorer`, ...; for Developers
`Projects`, `Worktrees`, `Copies`, `Archived sessions`; for Programs `Programs`, `Store apps` and
`Recorded installs`, with no size). In Storage it is `Drives`: `Highlights` and, after an analysis, one
entry per drive with its free space and the size in use. In Registry it is `Look for`: the kinds of issue
a scan looks through, each with its box. When an analysis left warnings, a `Warnings` row under the
entries opens them beside the list. The options of the section are not in this bar: `Options` above the
list (or `o`) opens them. In Cleanup the list shows every category one after another, so the bar is a menu: a
click scrolls the list to that category (opening it if it was folded) and the entry of the
category the list is at is highlighted as you scroll. The hint of each entry says how much of
the category is ticked (`all ticked`, `some ticked`, `none ticked`). In Developers, Storage and
Programs each entry is a list of its own and a click opens it.

**List.** The rows of the section, largest first unless you choose another order: a click on a
column title (`Item`, `Size`, `Date`, `Project`, ...) orders the list by that column, a second click
turns the order round, and an arrow shows the column and the direction (`s` and `S` do the same
from the keyboard). Rows without a value go last either way, rows inside a parent stay under it,
the rows of a group stay under its heading, and the categories of Cleanup keep their place. Each row has a box (ticked, empty, or
half-ticked when only some of its children are), a name with a second line that says what it is
or, for a blocked row, why it cannot be chosen, and the columns of the section. The whole cell
around the box is the button, so you do not have to aim at the square; a click on the rest of the
row selects it (the detail panel follows). The box in the header of the check column ticks or
clears everything that can be ticked, in every section that has boxes (it is half-ticked when
only some rows are on); items marked `caution` are never ticked by it, nor by a category box,
only by their own box. A caret folds and unfolds the rows under a parent. In Storage, and in the `Programs`, `Store apps`
and `Recorded installs` lists of Programs, the rows have no box: select a row and the buttons act on
it. In Cleanup, which has many rows, and in the `Programs` and `Store apps` lists of Programs, a
search box above the list filters them.

**Groups of rows.** The rows that belong together sit under a heading with its own box, which
ticks or clears every row under it that can be ticked (never a blocked one, never one marked
`caution`) and is half-ticked when only some are: the sections of Winapp2 in Cleanup
(`Internet`, `Utilities`, ...), the kinds of issue in Registry (`Missing shared DLLs`, ...), the
archived sessions by project and the worktrees by repository in Developers, and what a program left
behind, by kind, in Programs (`Files and folders`, `Registry`, `Services`, `Scheduled tasks`). A heading also says
how many rows it holds and what they add up to. The worktrees made by hand keep a heading without
a box: Xiox does not remove them.

**Categories in the list (Cleanup).** Each category starts with a header row that stays at the
top while its rows scroll: its own box (ticks or clears the whole category), a caret (folds it),
how many items are ticked, and the files and size found. A click on the header folds or opens
it. A category with more than 40 rows (`Applications`) starts folded; `Fold all` / `Open all`
above the list does every category at once, and a search opens the categories it found
something in.

**Detail.** In the inspector at the right of the list, when you ask for it with `Details` (above the list) or `i`: what the selected row says about itself, as `item`, `files`,
`size`, `level`, `mode` (`permanently`, `empties the Recycle Bin`,
`permanently (git)`), `why` and, when there is one, `warning`. A blocked row also gets a
`blocked` line with the reason. Some rows add lines below, for example which browser profile
holds how many cookies. In Storage a file or folder of the drive says its `path` or `folder`, its `size on disk` and its
`share` of the drive; in Programs a program says its `publisher`, `version`, `kind`, `folder` and `entry`, and a recorded
install lists the items it created.

**Map.** In the same place, with `Map` (above the list, beside `Details`) or `m`: the list as a map, each row a tile as large as
its size, so what weighs most is seen at once. The button is there once the list has sizes to compare (after `Analyze`): Cleanup,
Developers, Storage and Programs have it, Registry, which has no sizes, does not.

- In Cleanup the tiles stand inside their category and take the colour of their level (`Recommended` green, `Optional` blue, `Caution`
  amber, `Danger` red, a row that can only be looked at grey); under the map each level has its total. What a program left behind, in
  Programs, takes the colour of its level too. In Developers, Storage and the lists of Programs each tile has a colour of its own.
- A tile says its name, its size and its share of what the map shows. In Storage that share is of the rows listed, while the `Share`
  column of the list is of the whole drive: the two differ.
- The map shows the 24 largest rows, the rest as one grey tile; the rows under a project or an entry are inside its tile.
- Press a tile to go to its row: the list opens its category, scrolls there and selects it, and the tile is ringed while its row is the
  selected one. In Storage a tile of a folder that can be opened opens it, as its name in the list does, and the map follows the list.
- `Tab` reaches the tiles one by one and `Enter` presses one; `Esc` or `m` closes the map.

The panel stays beside the list and can be dragged wider (its width is remembered). While it is docked in a window narrower than
1200 px the list keeps the name, with the level under it, and the size, and `Details`, `Map` and `Options` are their icons
alone, named on hover and on focus. Dates in the list never break across two lines.

**Notices.** Coloured one-line strips above the list: a result, a warning, or an error or
refusal. A strip that has more to say holds a `Show 2 more lines` row: reach it with `Tab` and press
`Enter` or `Space` to open the extra lines under it, and again to close them. A result that
only half worked (some keys not fixed) is shown in the warning colour,
not as a success.

**Footer.** The keys of the open section that work now (`↑↓ move · space tick · ←→ fold · s order · a analyze · ↵ clean · ctrl f search · f6 next region`) and,
in some sections, a line about the selection (`Selected in Projects: 6.80 GB · 2 folders`). `space tick` is named only where a row
has a box: not in Storage, nor in the lists of Programs, nor in a list that is only shown.

While a job runs the lists are frozen: you cannot tick or untick anything, because the
selection is what the job is working on.

**Windows and the taskbar.** The window title names the open section (`Cleanup - Xiox`), so Alt+Tab
and the taskbar tell the sections apart. While a job runs the taskbar button shows its progress, and
when it ends while Xiox is behind other windows the button flashes once. The window never opens
larger than the work area of the screen it opens on (the saved size included), and the smallest size
(500 x 540, title bar included) fits the work area of a 1366 x 768 laptop at 125 % scaling. A folder dragged onto the window is offered to
Developers: a message asks `Add “<folder>” to the folders Developers analyzes?` and nothing is added
until you answer `Add`; anything that is not a folder only gets a message saying so.

**Theme.** Light or dark with the switch of the title bar, or with the three commands of the palette (`Ctrl`+`K`): `Light`, `Dark` and
the system's look, which follows the Windows theme, title bar included; the choice is kept for the next start. The accents are fixed
(the amber of Xiox): a deliberate choice, not a gap. The palette is Sigrid's (with verified contrast), so the window
does not follow the system's accent colour. What follows the system is what accessibility needs: the high-contrast (forced colours)
themes, reduced motion and the text size.

## Cleanup

Temporary files, caches, browser data, logs and the other things Windows and your programs
leave behind. This is the section the app opens in.

**Categories.** `Windows`, `Browser`, `Development & AI`, `Apps`, `Community (Winapp2)` and
`All drives`. Each shows `n items · m selected` and, after an analysis, the size found. The
rows of a category are its entries: the built-in ones (`Recycle Bin`, `User temporary files`,
`Windows temporary files`, `Memory dumps`, `Windows log files`, ...), a few special entries
described below and, in `Community (Winapp2)`, the rules of the Winapp2 catalog, grouped under headers
such as `Internet (3)`. All of them are in one list, one category after another. The search box
above the list looks through every category (name and description).

**How it works.** Three steps, in this order:

1. **Tick** what you want to look at. The entries that are on by default (the `Recommended`
   ones) start ticked.
2. **Analyze** (`a`). The app measures what is ticked and writes the files and the size next to
   each row. Nothing is deleted. You can stop it with `Cancel` (`Esc`): the rows it did not get
   to stay without a figure, and a notice says so.
3. **Clean** (`Enter`; the button reads `Clean 8 items`, with the number of ticked entries).
   The button is greyed out until an analysis is on screen, because Clean works on the analysis on
   screen; its hint says *Run “Analyze” and tick at least one item first.* It opens a confirmation; only its confirming button (`Clean 8 items`) starts the removal.

**Columns.** `Item`, `Level`, `Files` and `Size`. The level comes from the rule set:
`Recommended` when the entry is on by default, `Optional` when it is off by default, `Caution`
when it carries a warning (signing out of websites, losing history, ...).

**Everything here is deleted permanently**, except that the `Recycle Bin` entry empties the
Recycle Bin (its `mode` says `empties the Recycle Bin`, and the confirmation repeats that this
cannot be undone). Nothing in this section is moved to the Recycle Bin. This section
has no choice between the Recycle Bin and permanent removal: that choice belongs to
[Developers](#developers) and [Programs](#programs).

**Options** (`Options` above the list, or `o`). `Only delete Temp files older than 24 hours`: when it is on, temporary folders are
cleaned of files at least a day old, so a program that is writing a file right now keeps it.
`Hide empty items after analysis` leaves out of the list the unticked rows an analysis found nothing in.
`Scan all drives for extra files` and its four kinds are described under *All drives* below.
`Edit cookie keep list` opens `Documents\Xiox\cookie-keep-list.txt` in Notepad
(it creates the file if it is missing): one domain per line, and the cookies of those sites are
not removed. A last line says whether the Winapp2 rules are up to date.

**Your choices are kept.** What you tick and untick (except the folders under `All drives`) and the
options (`Only delete Temp files older than 24 hours`, `Hide empty items after analysis` and the
choices of `Scan all drives for extra files`) come back at the next start. Only the choices that differ from the defaults are saved, so
an item that a later version adds starts at its own default. A file that cannot be written is
reported under the options (`Choices not saved: ...`).

**Special entries.** Besides the file rules the section has entries that act on something other
than plain files. Each has a `Caution` warning that you read in the confirmation:

- *Cookies (with a keep list)*, *compact databases*, *Firefox and Thunderbird history*, *last
  download path* (Browser). Removing cookies signs you out of the websites you use, except the
  ones on your keep list.
- *Clipboard*, *DNS cache*, *Windows event logs*, *invalid shortcuts*.
- *Environment PATH* (removes entries that point to folders that no longer exist, and
  duplicates; a `.reg` backup goes to `Documents\Xiox`), *Network passwords* (saved credentials
  for network drives, shares, Remote Desktop and the FTP accounts of File Explorer; browser and
  Microsoft account passwords are not touched) and *old Windows data* (`Windows.old`: afterwards
  you cannot go back to the earlier version of Windows). These three act only on what **the last
  analysis showed**: without an analysis the entry is skipped with *Run Analyze first to see the
  items to remove*.
- *Clean free space*: overwrites the free space of the **system disk only** so that deleted
  files cannot be recovered. It can take hours, leaves at least 1 GB free while it writes (other
  programs may fail to write, so close them first), does not touch the MFT, other disks or the
  shadow copies, and **refuses on an SSD**. The files it writes live in a hidden folder that is
  always removed, even if the run is cancelled; if Windows crashes mid-run, the app removes the
  leftover folder the next time it starts.

**All drives.** With `Scan all drives for extra files` on (in `Options`, on by default), `Analyze` also looks through
every local fixed drive for leftovers outside the categories above and lists the folders that hold them under `All
drives`: temporary files and unfinished downloads (`.tmp`, `.temp`, `.crdownload`, `.part`, `.partial`), logs and
diagnostics (`.log`, rotated logs, `.etl`, crash dumps, `.hprof`), generated caches (GPU, shader and code caches, npm's),
and, only when you ask for them, folders shown for review (backups, session histories, offline web data), which can
never be ticked. These folders start unticked at the Caution level, are left out of the box in the header of the check column, of automatic cleaning
and of "Don't ask again", and the confirmation lists their files one by one. A file is removed only if it is still the
one the analysis saw and no program has it open.

- *What is not a leftover.* A `.dmp` is listed only when it starts as a Windows crash dump does: other programs give
  that extension to exports of their data. A `.log` that sits beside the files of a database (a browser's LevelDB
  stores, Windows' ESE stores, SQL Server, MySQL) is that database's journal and is never listed. The folders of version
  control, of keys (`.ssh`, `.gnupg`, `.aws`, `.kube`) and of cloud drives are never entered, and `Windows` is left to the
  categories above.
- *How long it takes.* While the catalog is analyzed, Xiox reads the file table (MFT) of each NTFS drive, which it
  can do as administrator, and learns which folders hold something it looks for: the search then opens those folders
  and skips the rest of the disk, and the progress bar says how far it is. A drive that is not NTFS, or a window
  without administrator rights, is walked folder by folder as before. An analysis longer than five seconds ends with
  a line that says where the time went: the catalog, the drives, whether their index could be read, how many folders
  were opened and how long the files took to check.

**Blocked entries.** An entry whose program is running cannot be ticked: *Close Google Chrome
to clean*. Close the program and analyze again. An entry that needs administrator rights shows
*Needs administrator: some folders are skipped* when you are not elevated, and its detail says
how many folders were skipped.

**After the clean.** The [report](#confirmations-cancel-and-the-report) replaces the list. When
you close it, the analysis goes with it (its figures are about files that are no longer there)
and your ticks stay: press `Analyze` again to see what is left.

## Registry

Registry entries that point to a file or a program that no longer exists: shared DLLs, file
extensions, ActiveX/COM classes, type libraries, fonts, application paths, help files, installer
folders, obsolete software, startup entries and the MUI cache.

**Look for (the sidebar).** One box per kind of problem: `Missing shared DLLs`, `Unused file
extensions`, `ActiveX and class problems`, `Type libraries`, `Fonts`, `Application paths`,
`Help files`, `Installer folders`, `Obsolete software`, `Run at startup` and `MUI cache`. All
start ticked. At least one must be ticked (*Tick at least one category to look through.*).

**Find issues** (`a`). Scans the ticked kinds, one at a time (the progress bar says which). It
does not change anything. The list shows `Issue` and `Registry key`; the detail adds the `data`
(the missing path). Unless the list is wide, `Registry key` is left out of the list, so that the path under each issue has the
room to be read; the key is in the detail. **Every issue the scan finds starts ticked**: untick what you want to keep,
or clear the box in the header of the list and tick only what you want. Nothing is changed until you press
`Fix N issues` and answer the question.

**Fix N issues** (`Enter`; with nothing ticked it reads `Fix` and is off). Opens a question, *Save a registry backup?*, with three buttons:

| Button | What it does |
|---|---|
| `Back up and fix N issues` | saves a `.reg` copy of the keys it is about to change in `Documents\Xiox` (the file is named `registry-backup-<date>_<time>.reg`, and an existing file is never overwritten), then fixes |
| `Fix N issues without a backup` | fixes without saving anything |
| `Cancel` | closes the question, nothing happens |

If the backup cannot be written, **nothing is fixed** and a notice says why (*Registry backup
failed (...): no repair was done.*).

**The result** is a notice (`Fixed 2 issues.`, with `Backup saved in: <path>` on the line behind
`Show 1 more line`). If some keys could not be changed it adds how many and why (*1 not fixed
(administrator rights are needed)*: start the app as administrator), and the strip turns to the
warning colour. When everything was fixed
the fixed issues leave the list; when something failed they stay.

**There is no restore button in the app.** To go back, double-click the `.reg` file of the
backup and let Windows merge it.

## Developers

One view over every project on the PC: build folders, git worktrees and archived sessions of
the coding agents (Claude Code, Codex, OpenCode and Pi). The projects are found from the folders
those agents worked in; you can add more folders to look through.

**Options.**

| Option | Meaning |
|---|---|
| `Days of inactivity` | how long a project must have been untouched to be suggested for cleaning (1 to 365, default 14) |
| `Copies without git: same files, at least (%)` | from which share of files in a project's history a folder without git is listed in `Copies` (30 to 100, default 80); it changes the list at once |
| `Deletion` | `Permanently` (default) or `To the Recycle Bin (recoverable)` |
| `Also analyze these folders` | also look through the folders in the list below |
| `Extra folders` | the folders you add with `Add folder…` (a folder picker opens) and take away with `Remove` (select one first); a folder dragged onto the window (once you answer `Add`), or added with `Add to Developers` in Storage, joins this list too |

**Tree or Flat.** In `Projects`, the button `Flat` before `Details` says how the projects are listed: not
pressed (default), in the folders they sit in; pressed, as one list of every project with its full path
under its name, so that the order by size runs over the whole list. It changes the rows, never what is
ticked. In a window narrower than 860 px the button moves under the title, with the list's other tools.

**Drive.** After an analysis a box above the list, `All drives`, can show one drive only (its name and
letter, or `Drive D:`). The lists, the counts, the box in the header and the button then cover that drive
only; what you ticked on another drive stays ticked but is not cleaned. A drive with nothing to show says
*No results on this drive. Choose another drive or All drives.*

These options, and the switch, are saved (see [Where things are stored](#where-things-are-stored)). A note under
`Deletion` reminds you that the Recycle Bin frees no space until you empty it, and that the
`Recycle Bin` entry of Cleanup empties it. If the settings cannot be saved a red line says so
(`Settings not saved: ...`) and the options only last until you close the app.

**Analyze** (`a`). Looks at the projects (the progress bar says the step it is on: `Reading sessions…`,
`Fast disk read…`, `Analyzing projects… 12 of 340`, `Archived sessions…`), then
shows the result with the time it took and how the sizes were measured (`sizes from the disk
MFT` or `folders measured one by one`). Until you analyze, the list says what to do. Warnings
go to the `Warnings` row of the sidebar (see **Warnings** below).
**The analysis stays when you open another section** and come back; a new analysis or a
cleaning replaces it.

**Categories.** Each has its own list, its own ticks and its own button:

| Category | Columns | The row is | The button |
|---|---|---|---|
| `Projects` | `Project · folder`, `Last use`, `Level`, `Size` | a project, with its build and dependency folders under it | `Clean 2 folders` |
| `Worktrees` | `Worktree`, `Repository`, `State`, `Size` | a git worktree created by an agent | `Remove 2 worktrees` |
| `Copies` | `Copy`, `State`, `Level`, `Size` | another copy of a project's repository, or a folder without git that holds its files | `Remove 2 copies` |
| `Archived sessions` | `Title`, `Harness`, `Project`, `Date`, `Size` | one archived agent session | `Delete 2 sessions` |

The category entries show how many items are ticked and the size the analysis found (`Copies` the size
of what it lists). The button
acts on **the open category only**; what you ticked in the other two is not touched, and the
confirmation says so (*Does not touch the other sections: 2 worktrees selected and 2 sessions
selected.*). Dates are written `YYYY-MM-DD`.

**Projects.** The projects sit in a tree of the folders they are in, as in Explorer: `D:\` holds
`Projects` and `Work`, `Projects` holds `acme-api`. A folder with no project of its own and a single
folder inside it is one row (`D:\Projects`, not `D:\` then `Projects`). Each folder shows what its
projects add up to, folds and opens with its arrow, a click or ←/→ (it starts open), and has a box
that ticks every project inside it that is not in use. The sort works inside each folder.
A project inside another project (`admin-ui` inside `tri-llm-gateway`) is not a folder of its own: it
sits under that project, named by its path below it, and is always in sight, even when the project
above is closed. The project above shows what it and the projects inside it add up to (its detail
has both figures, `size` and `with sub-projects`); its box and its arrow are about its own folders
only, which come before the projects inside it. A project at the root of a drive (`D:\`) never holds
the others. With `Flat` pressed there are no folders: every project, those inside others too, is a
row of the list with its full path as its second line and its own size only (`Flat` is the button before
`Details`). A project that cannot be ticked keeps its path there too: it is greyed out, and why it cannot be
ticked is in its details (`i`).
Each project has a box that ticks all its folders but those at the `Caution` level (half-ticked when only some are)
and, under it, the folders themselves (`target`, `node_modules`, `.venv`, ...), each with its own
box, level, size and reason (*Build output that cargo recreates.*, *Restored by npm install.*).
The folders of an inactive project that the engine recommends start ticked; a recently used
project's folders are up to you. The box in the header of the list ticks every folder of every project
that is not in use, but not those at the `Caution` level. A project an agent is using right now cannot be ticked: its row is greyed out
with *The project is in use by an agent: its folders are cleaned when the session is closed.*

**Worktrees.** The git worktrees that the agents created. They are removed by `git worktree
remove`, never forced, and **always permanently**, even with `To the Recycle Bin` selected (the
confirmation says so; the build folders inside a worktree do go to the Recycle Bin). The `State`
column says why one is safe to remove (*Merged into main*, *No changes since the last commit*) or
why it stays (*Unsaved changes: the worktree stays*; such rows are greyed out and cannot be
ticked). Worktrees created by hand are listed under `Other worktrees (created by hand, not
removed from here)`: they have no box and are information only.

**Copies.** After the analysis Xiox looks for the other copies of your repositories (those of the projects listed, and
those the agents' sessions worked in, also when they have nothing to clean),
anywhere on the PC, and for folders without git next to your projects that hold the same files
(`supads-work-0.3.5` beside `supads`). A copy is a repository with the same first commit or the same `origin`, or a
folder at least 80% of whose files are in a project's history (the percentage is in `Options`). They sit under their
project (the most recently used one when two of your projects are copies of each other), each with its
full path. `State` says `no own work` (clean, and everything in it is in the project too), `has own work`
(uncommitted changes or commits the project does not have), `not checked` (git could not tell) or, for a folder
without git, the share of the same files (`97% the same files`); `Level` is `Caution`, or `Danger` for a folder used or
changed in the last 24 hours or without git.

A clone at the `Caution` level that nothing blocks has a box; you tick each one by itself (the project's heading has no
box, and `All` does nothing here). `Remove 2 copies` opens the confirmation with each copy and its path, and one warning
per copy to read (*The whole folder goes, with the files git ignores (such as .env or local settings).*); it is never
skipped with `Don't ask again`. The copies go to the Recycle Bin, or permanently with `Permanently` in `Deletion`.
Right before, Xiox analyses each project again and removes a copy only if it is still the same folder, still a copy,
still without work of its own and not in use: otherwise the report lists it as skipped, with the reason. The other rows
have no box and say why under their name: work of their own, git could not tell, `Danger` (*used or changed in the last
24 hours: at the Danger level: not deleted from this window*), or no git (*it cannot be checked again right before
deleting it, so it is only listed here*). Those are removed by hand, or with `xiox clean --include` and
`--confirm-danger` in the command line.

A folder without git is told by what it holds, never by its name: Xiox takes 128 of its files (64 B to 1 MB, always the
same ones; not dependencies, build output or nested repositories) and asks git whether any version of a project ever had
them, whatever their names and places. Old and moved versions are found; the copies of a project without git, and
folders with fewer than 8 such files, are not. A partial clone is not asked (nothing is downloaded). This takes at most
30 seconds to read and 30 to ask.

The repositories of your projects and those beside them are read first, then those whose configuration names the same
origin as a project (or a project's folder, as a local clone does), then every other. The search asks git about every repository it finds (those the disk index saw when Xiox runs as
administrator, otherwise those within three folders of the drives and of your home), at most eight at a
time for at most 45 seconds, then looks at your projects for at most 90 more; if either runs out, a warning says what was left and `Copies` does not claim there is nothing. A `.git`
folder git would refuse costs nothing. With `--only-root` it looks only inside that folder.

**Warnings.** What the analysis could not read or finish (unreadable folders, a session store it
could not open, the search for copies stopped early) is not shown over the list: a `Warnings` row under
the categories counts the lines and opens them beside the list. Errors, answers to what you just did and
a failed project analysis stay over the list.

**Archived sessions.** The sessions the agents have archived: title, which agent, which project,
date and size (`database row only` for a session that lives in a database). They start unticked.
A session that is open in a running agent is greyed out (*In use by a running Claude Code
session*). With `To the Recycle Bin` selected, a copy of the session file goes to the Recycle Bin
before the session is deleted, when the file exists.

**Clean.** The button opens the confirmation. It says what will be removed and where it goes
(*The selected items go to the Recycle Bin.* or *The selected items will be deleted
permanently.*), then the figures (`2 folders on disk: 6.80 GB`) and one line per folder with its size.

- **Caution folders.** If you ticked folders at the `Caution` level the confirmation names them
  (`1 folder at the Caution level:`, with the reason of each) and shows a box, `I have read the
  warnings`. The `Clean` button stays greyed out until you tick it.
- **The Recycle Bin is too small.** When the Recycle Bin of a drive cannot take what you chose,
  the confirmation says so (*The Recycle Bin of D: has 0 B free, the cleanup moves 6.80 GB.
  Delete permanently this time?*) and the `Clean` button is replaced by the same words with `permanently` (`Delete 3 sessions permanently`). Press it
  to delete for good for this run only (the `Deletion` option does not change), or `Cancel` and
  make room. The Recycle Bin is never skipped silently.
- **Don't ask again.** Tick `Don't ask again for these items` before you confirm: a later cleaning
  whose items were all confirmed this way (for folders and sessions, with the same `Deletion`) starts
  without the confirmation, and any new item asks again. The box is not offered when the Recycle Bin
  is too small. `Restore confirmations` in [Settings](#settings) makes every cleaning ask again.
- **A stale analysis.** To clean folders or remove worktrees, an analysis older than 30 minutes is
  refused (*The analysis is too old: press “Analyze” again.*): the disk may have changed since.
- **Archived sessions are checked again** right before they are deleted: a session that has been
  reopened, unarchived or deleted since the analysis is skipped with a reason, never deleted.

**Space freed.** A cleaning that goes to the Recycle Bin frees no space yet: the report says
`Sent to the Recycle Bin` with the size, and the status row `Space freed: 0 B`. The space comes
back when you empty the Recycle Bin (the `Recycle Bin` entry of [Cleanup](#cleanup) does that).

## Storage

Shows where the space of each fixed drive goes, and the large files that the cleaning of caches does not cover. It is
read-only: it removes nothing and changes no setting of Windows. Its only actions open a folder in Explorer and add a
folder to [Developers](#developers). The list stays empty until you press `Analyze`; the analysis is kept when you open
another section.

**Analyze** (`a`) measures every fixed drive. As administrator the sizes of the NTFS drives come from the disk MFT; as a
standard user the folders are walked one by one (at most 350,000 entries and 30 seconds a drive), the folder sizes of a
drive read `≥ 12.40 GB`, and a warning says why. The status row says how many drives and highlights were found, the time
it took and how the sizes were measured (`sizes from the disk MFT` or `folders walked normally`). `Cancel` (`Esc`) stops
it; a cancelled analysis keeps the previous one when there is one (*Analysis cancelled. Showing the previous Storage
analysis.*). After a cleaning in Cleanup, Storage analyzes again by itself when it is shown (`Refreshing storage after
Cleanup…`), and comes back to the folder you were in.

**The drives (sidebar).** Its heading is `Drives`: `Highlights` first, then one entry per drive (`Windows (C:)`, with
`118.24 GB free of 476.94 GB` and the space used). A click opens it. The box `Filter by drive` above the list does the same;
its `All drives` shows `Highlights`. Storage has no options.

**Highlights.** Large things outside the cleaning of caches, largest first, with the columns `Location`, `Kind` and
`Size`. What to do about each one is in its details (`i`).

| Highlight | Listed when |
|---|---|
| `Fixed paging file (pagefile.sys)`, `Windows paging file (pagefile.sys)` | the paging file of the system drive has a size set by hand, or is automatic and 8 GB or more |
| `Windows hibernation file (hiberfil.sys)` | it is 512 MB or more (the `Windows hibernation file` entry of Cleanup turns hibernation off) |
| `Downloads folder` | it holds 500 MB or more; as administrator its largest subfolders are named |
| `System Volume Information` | the restore points of the system drive take 1 GB or more (measured only from the MFT, so as administrator) |
| `Virtual disk: …` | a `.vhdx` of WSL, Docker Desktop or Kiri is 500 MB or more (the `Compact WSL virtual disks` entry of Cleanup shrinks it) |
| `Duplicate install folder: …` | a numbered copy of 100 MB or more sits beside a folder of the same name in `Program Files` or `Program Files (x86)`, or in a folder just inside them (`Android Studio1` beside `Android Studio`) |

**A drive.** The columns are `Folder · file`, `Files`, `Share of drive` and `Size on disk`; the subtitle says
`358.70 GB used of 476.94 GB · 118.24 GB free · read-only`. The list holds the files at the root of the drive and its folders of
50 MB or more, at most 25 of each. `Browse all folders` lists everything at the root instead, whatever its size.
`Share of drive` is of the size of the whole drive; on a drive walked folder by folder it is `—`.

**Folders.** The name of a folder is a link: a click opens it, and the list becomes its contents, every file and folder,
largest first, with its path and size in the subtitle. The caret, `→` and `←` unfold and fold a folder in place, under
its row. `Enter` unfolds or folds a folder (in `Highlights` it opens it; the foot says `Open or fold`) and opens a file in
Explorer. `Up one level` goes back to the list you came from. A folder with more than 200 entries is shown 200 at a time:
the rows `Next entries` and `Previous entries` at the end turn the page, and a notice says `Page 2 · sort applies to this
page`. Without the MFT a page is measured for at most 30 seconds; what was not measured reads `≥ …` or `Unmeasured`, and a
notice says that the sizes are partial and that a subfolder opened on its own is measured on its own. Links and junctions
are not listed and not followed. In a folder a notice also says what the last Cleanup analysis found there (*Folder
preview matches 2 options. Cleanup acts on the selected options across all locations.*), and `Open Cleanup for all
locations` opens Cleanup.

**Open in Explorer** (the main button) opens the selected folder in Explorer, or the folder of the selected file with the
file selected. A path that is not on a local drive is refused (*That path cannot be opened safely.*), and one that is gone
says *Path no longer exists: …*.

**Add to Developers** (above the list) adds the selected folder to the `Extra folders` of Developers and saves it
(*Added D:\Work to Developers. Open Developers and press Analyze.*). Developers looks through it when `Also analyze these
folders` is on. A file is refused (*Only folders can be added to Developers.*).

**Details and map.** The details (`i`) give the path, the files, the size on disk and the share, and for a highlight what
to do. The map (`m`) is described in [The window](#the-window).

**It removes nothing.** Storage has no boxes, no clean button and no confirmation; the foot says *Read-only view: Xiox
never deletes personal or system files from Storage.* To free the space, use the entry of Cleanup that a highlight names,
Developers, Programs or Explorer.

## Programs

Removes a program completely: its own uninstaller first, then what it left behind, which you review before anything else
goes. It reads the programs Windows lists in `Apps` (the `Uninstall` keys of the machine and of your account) and the
Microsoft Store apps installed for your account. The section opens on the list, read the first time you open it.

**The lists (sidebar).** `Programs` (desktop programs: name, publisher, version, date and declared size, with the folder
under the name), `Store apps` and `Recorded installs` (what [the tray recorded](#starting-it)). `Find programs` (`a`)
reads them again. Opening the section or switching lists also refreshes them when Sentinel has added a record.
Desktop programs and Store apps show their local icon when available and a package symbol otherwise.
The search (`Ctrl+F`) looks in names and publishers. **Options:** `Show system components and apps`
(off: system components, updates and the Store apps that are part of Windows are hidden; on, they are listed with the
others and their details say *A system component: remove it only if you know what it is for.* The Store's framework
packages, the runtimes other apps need, are never listed),
`Use the quiet uninstaller when there is one` (the program is removed without its questions), `Back up the leftovers
before removing them` (on) and `Move files to the Recycle Bin` (off: files are deleted for good).

**Uninstall** (`Enter`) asks first (*Uninstall Zapper?*, with the program, publisher, version and folder). A desktop
program's own uninstaller then runs: answer its questions in its window, Xiox waits for it and for the helpers it starts.
A Store app is removed by Windows for your account (`Remove-AppxPackage`). If the program is still installed afterwards
(the uninstaller was cancelled or failed), a warning says so and **nothing else is removed**. **Remove without
uninstaller** (desktop programs only) is for a program whose uninstaller is missing or broken: no uninstaller runs, and
the program's folder, keys and `Uninstall` entry are found with the rest.

**What it left behind** is then listed in four groups: `Files and folders`, `Registry`, `Services` and `Scheduled tasks`,
each item with what it was found as (*the program's data*, *a shortcut to it*, *a service that runs it*...). It is found
by the program's folder, its name and publisher, its executables, its shortcuts, its services and tasks, its COM components
and, for a Store app, by its package family (its `Packages` folders, its registry and firewall entries). Windows' own
folders and everything outside the places programs use are never listed; when another installed program uses the same
folder, the deeper search stops and a note says so, so as not to take its files. What it is sure about starts ticked;
this includes matching app data in your profile and under the publisher's folder. Ambiguous files and crash dumps
require an individual tick, even when you select a whole group. Shared folders are excluded from recorded
items too. With recording on, what appeared between scans
is listed too, marked as *recorded at install*, and ticked only when it carries the program's folder or name.
`Keep them` (`Esc`) goes back to the list and removes nothing.

**Remove N items** (`Enter`) shows every selected path, how it will be removed and whether a backup is
saved. With the backup on, a copy of every item is saved first in
`%LOCALAPPDATA%\Xiox\uninstall\backups` (the files and folders, a `.reg` export of the keys and services, the registry values and the tasks' files); an item that cannot be
copied is kept, and if the backup cannot be made **nothing is removed**. A locked file selected for permanent deletion
may be scheduled for removal at the next restart. The report separates permanent deletions, files sent to the
Recycle Bin and pending removals. It lists skipped items and failures with reasons and gives the backup location.
Backups take up space. `Close` reads the lists again. Each removal of a program's leftovers is added to
`%LOCALAPPDATA%\Xiox\uninstall\history.json` (the cleanup of a recorded install is not).

**Recorded installs.** One row per installation the tray recorded: what was installed, when, by which installer, and how
many items it created. `Clean up after it` (`Enter`) checks which of them are still there and offers them for review as
above, once the program itself is gone (while it is installed, uninstall it from `Programs`: its recorded items come with
its leftovers). Only what carries the program's name starts ticked: other programs may have created something in the
same minutes. The record stays if you leave items unticked or if any removal is skipped, fails or awaits a restart.
`Forget this install` drops the record without removing anything else.

## Levels and blocked entries

Every entry has a level, the same words as in the command line:

| Level | Meaning |
|---|---|
| `Recommended` | Regenerates, or carries nothing that would be lost (caches, build output). |
| `Optional` | Can be lost, but you may still want it (dependencies, sessions, entries that are off by default). |
| `Caution` | Needs your judgement: it may sign you out, delete history, or take long to rebuild. Read its warning. |
| `Danger` | Risky to remove: a copy of a project used or changed in the last 24 hours, or without git ([Developers](#developers)). It can only be looked at. |

The level is a colour and a word on the row, in the detail box and in the confirmation. The page
does not decide levels: they come from the engine. Storage's rows have no level. In Programs the programs and the
recorded installs have none. A leftover keeps its level when you change its tick. `Caution` items require an individual choice.

A **blocked** entry is greyed out, its box cannot be ticked, `All` skips it, and the second line
of the row says why. The reason is a fact about your PC right now:

| Where | Reason shown |
|---|---|
| Cleanup | *Close Google Chrome to clean* (the program is running); *... : this option cannot be used* (the rule is not supported on this system); *Needs administrator: some folders are skipped* |
| Projects | *The project is in use by an agent: its folders are cleaned when the session is closed.*, or the reason it is locked or unreachable |
| Worktrees | the `State` reason, for example *Unsaved changes: the worktree stays* |
| Archived sessions | *In use by a running Claude Code session* (or another agent) |

Storage and Programs have no blocked entries.

A blocked entry cannot be removed from the app by any means. To clean it, change the fact (close
the program, close the agent session, commit or discard the changes) and analyze again.

## Confirmations, cancel and the report

**The confirmation.** Every removal and every registry fix goes through
one: a window in front of the page, with the title of the action (`Start cleaning?`, `Clean the
selected folders?`, `Save a registry backup?`, `Uninstall Zapper?`), what will happen, the list
of what will be touched, the warnings and its buttons. While it is open the rest of the window is
inert: you cannot click or Tab behind it, and nothing can be ticked or unticked (what the
warnings describe must be what runs). `Esc` or `Cancel` closes it and nothing runs.

- **Cleanup** asks `Start cleaning?` with *The selected files will be deleted permanently. Files in
  use are left where they are.*, followed by `Warnings for the chosen options`: one line for each
  chosen entry that has a warning (cookies, emptying the Recycle Bin, an application cache that
  has to be downloaded again, ...). The confirming button (`Clean 8 items`) starts.
- **Developers** asks about folders, worktrees or sessions, as described above.
- **Registry** is described in its chapter.
- **Programs** asks `Uninstall Zapper?` before a program is removed (`Remove Zapper without its uninstaller?` for
  `Remove without uninstaller`, whose button is `Look for Zapper's files`), and `Remove 3 items?` before its leftovers
  go, as described in [its chapter](#programs).

When a confirmation opens, the focus goes to `Cancel`, in every confirmation. The buttons ignore `Enter` and `Space` for 300
milliseconds after the confirmation opens, and ignore a key that is held down: the `Enter` that
opened the confirmation (or that you are still holding) must never also confirm it. A mouse click
is never held back.

**Cancel.** While an analysis or a cleaning runs in Cleanup or Developers, or Storage reads the drives or a folder, a `Cancel` button
(`Esc`) appears in the top bar. It stops before the next file or item; it does not undo what was
already done. An analysis that is cancelled keeps what it had found (the other rows have no
figure and a notice says so); a cleaning that is cancelled ends with a report of what was done,
marked as cancelled (*Cancelled: the items not yet started stayed where they were.*). While it is
stopping the button reads `Cancelling…`. In Storage, a cancelled analysis keeps the previous one when there was one
(*Analysis cancelled. Showing the previous Storage analysis.*). Registry has no cancel: its jobs are short. Programs has
none either: Xiox waits for the program's own uninstaller, and one that shows a window is cancelled there.

**The report.** When a cleaning ends (done, cancelled, or stopped by an internal error) a report
replaces the list:

| Part | What it says |
|---|---|
| title | `Cleanup done`, `Cleanup cancelled`, `Cleanup not run`, `Cleanup interrupted`. Programs shows the app or recorded installation and a separate status badge. |
| `Measured space freed` | In Programs, `Permanently deleted data` counts the size of files deleted for good. Copies in backups still take up disk space. |
| `Sent to the Recycle Bin` | what went to the Recycle Bin (shown only when something did) |
| the counts | `Files deleted`, `Folders deleted`, `Duration`. Programs counts items removed, pending, skipped and failed. |
| notes | for example *Some files could not be removed. They are listed below.* |
| `By category` | the freed size per category, largest first; when more than one category freed something, a ring beside the figures shows their shares (the six largest, the rest as `Other`), with the total in its centre |
| `Skipped (n)` | what was left alone, one line each: the item and the reason (*In use by another program*, *Left: protected or unreadable*, *Not started: the cleanup was cancelled*; in Programs, *no copy could be saved in the backup*); the full path is on a line of its own under it |
| `Failed (n)` | what was tried and refused (*Access denied*) |
| `Items (n)` | In Cleanup, expand an entry to see its size, counts and details. In Programs, expand a group under `Cleanup details` to see each path and its outcome. |

**Skipped** means left alone on purpose, or in use, or changed: nothing went wrong, it is simply
still there. **Failed** means a removal was attempted and refused by Windows.

`Save as text…` (shown when the report can be saved; not in Programs) opens the Windows save dialog, proposing
`Xiox report.txt`, and writes the report as plain text. The dialog belongs to the program, not to
the page. The report then says *Report saved to <path>* or *Report not saved: <why>*; cancelling
the dialog changes nothing. `Close` (or `Esc`) closes the report.

## Safety

The engine is written so that a mistake costs a skipped entry, not your work. In plain words:

- **Nothing is hidden.** Everything the section found is in the list, with its level and its
  reason. What cannot be removed is shown too, with the reason, not left out. Two options leave rows
  out, and say so in their names: in Programs, `Show system components and apps`, while it is off,
  leaves out system components, updates and Windows' own apps (framework packages are never listed);
  in Cleanup, `Hide empty items after analysis` leaves out the entries that found nothing.
- **Nothing runs by itself.** Opening the app, switching section or analyzing never deletes
  anything, and Storage never deletes at all. A removal needs, in this order, an analysis on screen
  (Cleanup and Developers), a press of the main button and a click on the confirmation. The
  confirmation is skipped only when every selected item was confirmed before with `Don't ask again
  for these items` (`Restore confirmations` in Settings brings it back). The one cleaning that runs
  on its own is `Clean automatically`, off until you switch it on in Settings. Some entries start
  ticked (the `Recommended` ones in Cleanup, the engine's recommendation in Developers, the
  leftovers Programs is sure about); the ticks are in plain sight and the confirmation lists exactly
  what it is about to do.
- **Pressing a key is not confirming.** `Enter` only opens the confirmation (or starts the
  cleaning, when every ticked item was already confirmed with "Don't ask again" and the
  confirmation is skipped). Inside it, `Enter`
  and `Space` are ignored for the first 300 ms and while held.
- **What you read is what runs.** The ticks are frozen while a job runs or a confirmation is
  open, and the removal works on the analysis you were looking at, not on a newer one.
- **The analysis is checked again.** In Developers an analysis older than 30 minutes is refused,
  only items the analysis itself would plan are accepted, and archived sessions are looked up
  again right before they are deleted. The Cleanup entries that need an analysis (PATH, network
  passwords, old Windows data) act only on what that analysis showed.
- **Unsaved work is never the price.** A worktree with uncommitted changes, a project an agent is
  using and a session that is open are blocked. Worktrees go through `git worktree remove`, never
  forced.
- **Protected locations are refused.** The cleaner's safety guard refuses system locations,
  drive roots and folders directly under a drive root, and no link (symbolic link or junction) is
  followed.
- **A program's leftovers wait for its uninstaller.** In Programs, if the program is still
  installed after its uninstaller ran, nothing else is removed. With `Back up the leftovers before
  removing them` on, an item that cannot be copied stays where it is, and if the backup cannot be
  made nothing is removed.
- **Windows keeps what it needs.** Before fixing the registry the app offers a `.reg` backup,
  and a fix that was asked to make a backup and could not make it does not run.
- **The window cannot name a path.** The page that draws the window sends clicks and keys, never a
  path: the folder picker and the save dialog are opened by the program itself, and the page has
  no access to your files, to the network or to a shell. The only network use is the download of
  the Winapp2 rules, done by the engine.
- **A refusal says why.** If something is refused, the reason appears in a red strip above the
  list (see [Troubleshooting](#troubleshooting)). A refusal changes nothing.

## Keyboard

Every function can be reached from the keyboard. The keys below work when no text field has the
focus (so typing in a search box never presses anything), no confirmation is open (unless noted)
and no `Ctrl`, `Alt` or `Windows` key is held. They press only what the screen offers: a button
that is greyed out ignores its key.

| Key | What it does |
|---|---|
| `Ctrl`+`K` | the command palette: every command with its key, the views, and the look commands (`Light`, `Dark`, the system's, `Glass`) |
| `Ctrl`+`F` | the search box of the list |
| `F6` `Shift`+`F6` | move between the sidebar, the content and the inspector |
| `↑` `↓` | move the selection one row |
| `PageUp` `PageDown` | move ten rows |
| `Home` `End` | first and last row |
| `→` `←` | unfold and fold the rows under a project or an entry |
| `Space` | tick or untick the selected row, or every row under the selected heading (not while a job runs, not on a blocked row; Storage has nothing to tick) |
| `s` / `S` | order the list by the next column / turn the order round |
| `i` / `o` | open or close the inspector on the details of the selected row / on the options of the section |
| `m` | open or close the map of the list (where the list has sizes) |
| `a` | `Analyze` in Cleanup, Developers and Storage, `Find issues` in Registry, `Find programs` in Programs |
| `Enter` | in the list, the section's main button, which opens the confirmation: `Clean` in Cleanup, `Clean`, `Remove` or `Delete` in Developers, `Fix` in Registry, `Uninstall` in Programs and, among the leftovers, `Remove N items`. In `Recorded installs` it is `Clean up after it`. In Storage it opens or folds the selected folder, and on another row it is `Open in Explorer`. A focused button presses itself |
| `Esc` | in this order: the open menu, palette or inspector; the confirmation (its `Cancel`); leave a text field; close the report; cancel the running job; in Programs, leave the leftovers (`Keep them` or `Done`) |
| `Tab` `Shift`+`Tab` | next and previous control |

A key held down does not repeat an action: one `Enter` is one press, so a held `Enter` cannot run
on past the confirmation it just opened. The arrows do repeat, that is how a long list is crossed.
The footer shows the keys of the open section, taken from the command registry, so what it says
and what the keys do agree. The commands are Sigrid's registry (`useCommand`): `Ctrl`+`K` lists them all, with the actions of the open section.

**Tab order.** The title bar (the views; the switch of light and dark; the `Commands` button; the window buttons), the categories of
the sidebar, then the main panel (in `Projects` the button `Flat`, then `Details`, `Map` and `Options`, the search box,
the list with its top check box), the inspector when it is
open, and last the buttons of the section. The list is **one** Tab stop: once in it, move with the
arrows and tick with `Space`; the boxes and carets of its rows are for the mouse. The inspector
can be reached too (`F6`), so a long reason can be scrolled with the arrows. A visible ring shows
where the focus is.

**In a confirmation.** The focus starts on `Cancel`. `Tab` and `Shift`+`Tab` cycle through its controls and never leave it;
`Enter` or `Space` press the button that has the focus; `Esc` or a click outside closes it; the title bar stays free, so the window can be moved and closed. Because of the guard
described above, the buttons ignore `Enter` and `Space` for 300 ms after the confirmation opens
and while the key is held down. When it closes, the focus goes back to where it was.

**Zoom and copying.** These work everywhere, in a text field and in a confirmation too:

| Key | What it does |
|---|---|
| `Ctrl`+`+` (or `Ctrl`+`=`), `Ctrl`+`-` | make the window's content larger or smaller, from 50 % to 200 % in steps of 10 % |
| `Ctrl`+wheel | the same, one step per notch |
| `Ctrl`+`0` | back to 100 % |
| `Ctrl`+`A` | in a text field, its text |
| `Ctrl`+`C` | copy what is selected |

The zoom is remembered for the next start (a level saved by an earlier version, 67 %, 125 % or 175 %, reads as the nearest step: 70 %, 130 %, 180 %). The window is not a web page: buttons, rows and titles
cannot be selected and keep the arrow pointer, the right button opens a menu only on selected text
(`Copy`) and in a text field (the editing commands), and the browser keys (`F5`, `Ctrl`+`R`,
`Ctrl`+`P`, `Ctrl`+`F`, `F12`, `Alt`+`←`, the mouse's back button) do nothing. What is worth copying
can be selected with the mouse: the paths and reasons of the detail panel, the report, the notices
and the text of a confirmation.

## Settings

Settings is a view, the sixth and last tab: open it with the `Settings` tab or the command `Go to Settings`. Its sidebar lists its
sections, `Appearance`, `Confirmations`, `Sentinel` and `About`, and a click scrolls to one. `Appearance` says where the theme is
(`Theme`, with the button `Open the commands`: the switch of the title bar and the palette; there is no switch of its own here),
has, in the window and not in a browser, the switch `Glass window`: it changes at once and the window keeps the choice for the
next start (the same choice is the command `Glass` of the palette), then the choices of motion and of sound.
`Confirmations` (`Skip confirmation`) says for how many items you ticked `Don't ask again for these items` in a confirmation of
Cleanup or Developers; `Restore confirmations` makes every cleaning ask again.
`Sentinel` is [the tray](#starting-it), shown only in a window on your own profile (not with `--only-root` or another account's
administrator password): `Keep Xiox in the tray`, then `Start with Windows`, `Watch for growth`, `Record installations` and
`Clean automatically` (`Every day`, `Every week` or `Every month`), greyed out while the tray is off, and `Recent alerts`.
`About Xiox`: `Version` (the program's number, such as `0.5.1`) and `Rules`, the state of the
cleaning rules, and where they come from:

- `Winapp2: version 260915` when the rules are loaded, `Winapp2: loading` while they are being
  read, `Winapp2: not downloaded yet` when no copy is available.
- The attribution that the Winapp2 licence asks for: *The cleaning rules for applications come
  from Winapp2 (https://github.com/MoscaDotTo/Winapp2), licence CC-BY-SA-4.0, downloaded at every
  start.*

Leave Settings by opening a section. Settings does not open while a confirmation is up.

The Winapp2 rules are downloaded when the app starts and stored outside the executable (see the
next chapter). Their licence stays their own.

## Where things are stored

| What | Where |
|---|---|
| The settings of the app: the Developers options (`developers`), the Cleanup choices (`cleanup`), the tray's switches (`sentinel`), automatic cleaning (`autoclean`) and the remembered confirmations (`confirmations`), one section each | `pref.json` in the program's folder, beside `xiox-ui.exe` |
| The window's size and position, its theme for the first frame of the next start, and its glass | `window.json`, `window-theme` and `window-material` in the program's folder (Imago's files) |
| The look, the theme, the folded sidebar, the zoom, and the motion and sound choices of the page | the window's own storage (Imago keeps them there) |
| Registry backups | `Documents\Xiox\registry-backup-<date>_<time>.reg` |
| Backup of the registry keys an `Applications` rule is about to delete | `Documents\Xiox\rules-backup-<date>_<time>.reg` |
| The cookie keep list | `Documents\Xiox\cookie-keep-list.txt` |
| `.reg` backup of an Environment PATH change | `Documents\Xiox` |
| The Winapp2 rules | `%ProgramData%\Xiox\winapp2\` |
| `.reg` backup of the FTP accounts that `Network passwords` deletes | `%LOCALAPPDATA%\Xiox\backup` (readable only by you and the administrators) |
| What the tray program remembers, with its last 50 alerts | `sentinel.json` in the program's folder |
| Cache of the agent-session listing | `%LOCALAPPDATA%\Xiox\mukade` |
| Recorded installs, backups of what Programs removed, and its history | `%LOCALAPPDATA%\Xiox\uninstall` (`logs`, `backups`, `history.json`) |
| Reports | nowhere, unless you press `Save as text…` and choose a place |

`Documents` is your Documents folder (`%USERPROFILE%\Documents`). The app writes nothing else
outside the places you choose. A window saved on a monitor that is gone comes back inside the monitors there are now; the fixtures window
and `--only-root` keep neither the position nor the theme; a settings file
that cannot be written is reported in the window (`Settings not saved: ...`, `Choices not saved: ...`).

The settings and the window's files sit beside the program, so the portable copy keeps them in its own folder; an update keeps
them. The first start of a version that keeps them there takes what an older version kept in `%APPDATA%\Xiox` (`settings.json`,
`window.json`, `window-theme`, `window-material`) and leaves those files where they are; the Developers options are read from the
old `settings.json` until you change one. A `pref.json` broken by hand is kept as `pref.json.bad` before a new one is written.

## Troubleshooting

**A button is greyed out.** Point at it to read why. The reason is one of these: a job is running (wait for
it, or `Cancel`); a confirmation is open (answer it); nothing is ticked (in Programs, which has no ticks, the list
is empty); there is no analysis yet (Cleanup: *Analyze first: Clean works on the analysis on screen.*; Storage:
press `Analyze`; Programs: press `Find programs`); or the report is open (close it).

**A row cannot be ticked.** It is blocked: read the second line of the row, or the `blocked` line
of the detail. See [Levels and blocked entries](#levels-and-blocked-entries).

**A red strip above the list.** The last thing you asked was refused, and it says why. The ones
you are most likely to meet:

| Message | What to do |
|---|---|
| *Wait for the running job to finish.* | the app is busy; wait, or `Cancel` |
| *Close the confirmation first.* | answer the open confirmation |
| *Select something to clean first.* / *Nothing is selected in this list.* | tick something |
| *Analyze first: Clean works on the analysis on screen.* | press `Analyze` |
| *The analysis is too old: press “Analyze” again.* | analyze again (the limit is 30 minutes) |
| *Read the warnings and tick “I have read the warnings” first.* | tick the box in the confirmation |
| *Tick at least one category to look through.* | Registry: tick a kind of problem |
| *Registry backup failed (…): no repair was done.* | fix the cause (disk full, no rights) and try again |

**Registry: `n not fixed (administrator rights are needed)`.** You are running as a standard
user, so keys under `HKLM` cannot be changed. Close the window, choose **Run as administrator**
and scan again.

**Cleanup: `n folders skipped: they need administrator rights`.** Same cause: some system folders
could not be read or cleaned as a standard user.

**Programs: `n items were not removed: some need administrator rights.`** Same cause: some of the
leftovers are in places a standard user cannot change.

**Programs: `<program> is still installed: its uninstaller was cancelled or did not finish. Nothing
else was removed.`** The program's own uninstaller was closed before it ended, or it failed. Press
`Uninstall` again and answer its questions; if its uninstaller is missing or broken, use `Remove without
uninstaller`.

**The report lists Skipped or Failed items.** `Skipped` items are still there: they were in use
(close the program and run again), changed since the analysis, or protected. `Failed` ones were
refused by Windows. Analyze again to see what is left; items that are still blocked say why.

**Space was not freed after a Developers cleaning or a Programs removal.** It went to the Recycle
Bin because `To the Recycle Bin (recoverable)` (Developers) or `Move files to the Recycle Bin`
(Programs) was chosen. Empty it with the `Recycle Bin` entry of Cleanup, or go back to `Permanently`
(Developers) and turn the Programs switch off.

**A Developers warning made of an agent's name and an error (`Opencode: ...`).** The list of that
agent's sessions was not readable, so the projects only that agent knows are not in this
analysis. The rest of the warning says what failed; the rest of the analysis is valid. A warning
such as `Opencode: 3 sessions without a working folder ignored` only says that some sessions were left out.

**`Winapp2: not downloaded yet` in Settings.** No copy of the Winapp2 rules is available yet. The
built-in entries still work; the Winapp2 entries of `Applications` appear once the rules are
there.

**The window opens in the middle, not where I left it.** Its saved place (`window.json`) was missing or
could not be read. A place that no longer fits your screens is not ignored: the window is moved and cut
until it is inside the monitors there are now.

**Starting the app again does nothing.** There is already a window: the second start brings it
to the front. Look for it in the taskbar.

**The window went blank, or a message says it stopped working.** The component Windows uses to
draw the window (Microsoft Edge WebView2) failed. Xiox reloads the page by itself, up to three
times a minute; after that, or when the page stops responding, it asks *The Xiox window stopped
responding. Reload it?* (`Yes` or `No`). `Reload interface` in the window menu (`Alt`+`Space`) reloads
it by hand. If the component stopped altogether, the window is built again where it was. A reload does
not touch a running job: it goes on, and the window shows it again. If the window cannot be built
again, Xiox says *The Xiox window could not be restored. Xiox will close.* and closes: analyze again
to see where things are.

## The command line and the observer

The desktop app and the `xiox` command line are two programs on the same engine: the same safety
rules, the same levels, the same guard that refuses protected locations. They differ in who they
are for and in what they cover.

| | Desktop app | `xiox` |
|---|---|---|
| Administrator | asks once, at start (production build) | never asks |
| Scope | the whole PC: files, registry, installed programs, disk use and **every** project | **one** project at a time |
| Categories for projects | `Projects`, `Worktrees`, `Copies` (clones only), `Archived sessions` | builds, worktrees, copies of the repository, named folders, folders agent sessions made, logs, sessions |
| Output | a window | text, or JSON for scripts and agents |
| Confirmation | a dialog | a summary and a y/N question (`--yes` skips it) |

Use the app to see and clean up after your projects as a whole; use `xiox` for one project
(`xiox analyze`, `xiox clean`), inside a script, or from an AI agent. The full guide is
[`xiox-cli.md`](xiox-cli.md).

`xiox observe` is a third program: a process that an agent harness or a script starts for one
project, which reports what has appeared since it started and never removes anything (see
[`xiox-observe.md`](xiox-observe.md)). The desktop app starts no observer; the tray's `Watch for growth`
checks projects with the same thresholds (see [Starting it](#starting-it)).
