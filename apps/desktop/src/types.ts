// The view contract (Rust -> TypeScript). `crates/xiox-core/src/view.rs` mirrors it field for field.
// The page renders whatever SectionView it receives and sends intents; it decides nothing.

export type SectionId = 'cleanup' | 'registry' | 'developers' | 'storage' | 'programs';
export type Tone = 'info' | 'ok' | 'warn' | 'error';
export type LevelView = 'recommended' | 'optional' | 'caution' | 'danger';
export type Check = 'on' | 'off' | 'mixed' | 'none';
/** `group` is a category header of a list that shows its categories one after another: it carries the category's own check box, count and size. `header` is a plain sub-heading. */
export type RowKind = 'item' | 'header' | 'child' | 'group';
export type ColumnKind = 'name' | 'cell' | 'count' | 'level' | 'size';

export interface AppInfo { version: string; admin: boolean; ramTotalBytes: number; profileMismatch: string | null; fake: boolean }
export interface AboutView { version: string; winapp2: string; attribution: string }
export interface ConfirmationsView { remembered: number }
/** The tray program's switches; `available` is false in a window that must not touch it (`--only-root`). */
export interface SentinelSettings { inTray: boolean; startWithWindows: boolean; watch: boolean; recordInstalls: boolean }
export interface AlertView { atMs: number; title: string; text: string }
export interface AutoClean { enabled: boolean; everyDays: number }
export interface SentinelView extends SentinelSettings { available: boolean; alerts: AlertView[]; auto: AutoClean }
export interface JobView { label: string; fraction: number; detail: string | null }
export interface StatusView { badge: string; text: string }
export interface NavItem { id: string; name: string; note: string | null; bytes: number | null; active: boolean }
export interface ChoiceItem { id: string; label: string }
export type OptionView =
  | { kind: 'toggle'; id: string; label: string; on: boolean; enabled: boolean; hint: string | null }
  | { kind: 'number'; id: string; label: string; value: number; min: number; max: number; enabled: boolean }
  | { kind: 'choice'; id: string; label: string; value: string; choices: ChoiceItem[]; enabled: boolean }
  | { kind: 'list'; id: string; label: string; items: string[]; selected: number | null; enabled: boolean; addLabel: string; removeLabel: string; empty: string }
  | { kind: 'button'; id: string; label: string; enabled: boolean; hint: string | null }
  | { kind: 'text'; text: string; tone: Tone; hint: string | null };
export interface ColumnView { title: string; kind: ColumnKind }
export interface RowView {
  id: string; kind: RowKind; parent: string | null; check: Check; enabled: boolean;
  explorable?: boolean;
  expanded?: boolean;
  storagePage?: boolean;
  icon?: string;
  name: string; sub: string | null; level: LevelView | null; cells: string[];
  bytes: number | null; sizeText: string | null; muted: boolean; why: string | null;
  detail: [string, string][]; lines: string[];
}
export interface NoticeView { tone: Tone; text: string; more: string[] }
export interface ActionView { id: string; label: string; key: string | null; enabled: boolean; primary: boolean }
export interface ButtonView { id: string; label: string; enabled: boolean; primary: boolean }
export interface DialogView {
  id: string; title: string; text: string[]; summary: string[]; permanent: boolean; rows: [string, string][];
  warningsTitle: string | null; warnings: string[]; cautionTitle: string | null; cautions: [string, string][];
  ack: boolean | null; remember: boolean | null; error: string | null; buttons: ButtonView[];
}
export interface ReportLine { item: string; why: string; path: string }
export interface ReportItem { name: string; freedBytes: number; removed: number; left: number; note: string | null; lines: string[] }
export interface SavedView { text: string; ok: boolean }
export interface ReportView {
  title: string; freedBytes: number; recycledBytes: number; files: number; dirs: number; elapsedMs: number;
  cancelled: boolean; notes: NoticeView[]; byCategory: [string, number][]; skipped: ReportLine[]; failed: ReportLine[];
  items: ReportItem[]; canSave: boolean; saved: SavedView | null;
}
export interface EmptyView { title: string; text: string }
export interface SearchView { placeholder: string; value: string }
export interface SectionView {
  section: SectionId; rev: number; job: JobView | null; status: StatusView;
  nav: NavItem[]; options: OptionView[]; title: string; subtitle: string;
  columns: ColumnView[]; rows: RowView[]; bulk: boolean; empty: EmptyView | null;
  notices: NoticeView[]; warnings: string[]; actions: ActionView[]; search: SearchView | null;
  drive?: string;
  drives?: ChoiceItem[];
  /** The size the list's shares are of (in Storage, the drive's): the map gives each part its share of it, as the list does. */
  shareOf?: number;
  dialog: DialogView | null; report: ReportView | null; footer: string | null;
}
export interface CmdError { kind: 'refused' | 'failed'; message: string }

export type DriveScanKind = 'temporary' | 'logs' | 'caches' | 'reviewOnly' | 'diskSage';
export type CleanupIntent =
  | { kind: 'toggle'; row: string } | { kind: 'selectAll'; on: boolean } | { kind: 'setOnlyOld'; on: boolean }
  | { kind: 'setHideEmpty'; on: boolean } | { kind: 'setDriveScan'; on: boolean }
  | { kind: 'setDriveType'; target: DriveScanKind; on: boolean }
  | { kind: 'search'; text: string } | { kind: 'setDrive'; letter: string | null } | { kind: 'analyze' }
  | { kind: 'analyzeAndClean' }
  | { kind: 'openConfirm' } | { kind: 'setAck'; on: boolean } | { kind: 'setRemember'; on: boolean }
  | { kind: 'reviewPage'; next: boolean } | { kind: 'confirm' }
  | { kind: 'closeDialog' } | { kind: 'cancel' } | { kind: 'openKeepList' } | { kind: 'refreshProcesses' };
export type RegistryIntent =
  | { kind: 'toggleCategory'; index: number } | { kind: 'toggle'; row: string } | { kind: 'selectAll'; on: boolean }
  | { kind: 'scan' } | { kind: 'openFix' } | { kind: 'fix'; backup: boolean } | { kind: 'closeDialog' };
export type DevIntent =
  | { kind: 'select'; category: 'projects' | 'worktrees' | 'copies' | 'sessions' } | { kind: 'toggle'; row: string; drive?: string } | { kind: 'selectAll'; on: boolean; drive?: string }
  | { kind: 'setDrive'; letter: string | null }
  | { kind: 'setInactiveDays'; days: number } | { kind: 'setCopyShare'; percent: number } | { kind: 'setRemoveMode'; mode: 'recycle' | 'permanent' } | { kind: 'setLayout'; layout: 'tree' | 'flat' }
  | { kind: 'setScanRoots'; on: boolean }
  | { kind: 'setEmbeddingGemma'; on: boolean }
  | { kind: 'selectRoot'; index: number | null } | { kind: 'removeRoot' } | { kind: 'analyze' } | { kind: 'openConfirm'; drive?: string }
  | { kind: 'setAck'; on: boolean } | { kind: 'setRemember'; on: boolean } | { kind: 'confirm' } | { kind: 'permanent' } | { kind: 'closeDialog' } | { kind: 'cancel' };
export type StorageIntent =
  | { kind: 'select'; target: string } | { kind: 'analyze' } | { kind: 'cancel' }
  | { kind: 'explore'; row: string } | { kind: 'up' }
  | { kind: 'setExpanded'; row: string; open: boolean }
  | { kind: 'browseDrive' } | { kind: 'turnPage'; row: string }
  | { kind: 'openFolder'; row: string } | { kind: 'addToDevelopers'; row: string };
export type ProgramsCategory = 'desktop' | 'store' | 'installs';
export type ProgramsIntent =
  | { kind: 'select'; category: ProgramsCategory } | { kind: 'analyze' } | { kind: 'search'; text: string }
  | { kind: 'setShowSystem'; on: boolean } | { kind: 'setQuiet'; on: boolean } | { kind: 'setBackup'; on: boolean } | { kind: 'setRecycle'; on: boolean }
  | { kind: 'openConfirm'; row: string; force: boolean } | { kind: 'review'; row: string } | { kind: 'deleteLog'; row: string }
  | { kind: 'toggle'; row: string } | { kind: 'selectAll'; on: boolean } | { kind: 'openRemove' } | { kind: 'confirm' } | { kind: 'closeDialog' };
export type AnyIntent = CleanupIntent | RegistryIntent | DevIntent | StorageIntent | ProgramsIntent;
