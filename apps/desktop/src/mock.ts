// The Tauri commands answered without Tauri (the browser at `npm run dev`, the Playwright smoke
// test): one MockModel over fixtures/views.json, an emitter standing in for the `xiox:view` event.

import fixture from '../fixtures/views.json' with { type: 'json' };
import { MockModel, type Fixture } from './mockmodel.ts';
import type { AnyIntent, AutoClean, SectionId, SectionView, SentinelSettings } from './types.ts';

const model = new MockModel(fixture as unknown as Fixture);
const listeners = new Set<(view: SectionView) => void>();

function emit(view: SectionView): void {
  for (const listener of listeners) listener(view);
}

export function onMockView(handler: (view: SectionView) => void): void {
  listeners.add(handler);
}

/**
 * The profile warning (`AppInfo.profileMismatch`). The page reads app info once at start, so the smoke script sets
 * it with `setMismatch` and reloads; sessionStorage carries it across the reload (and is only a convenience: without it the warning is simply absent).
 */
const MISMATCH_KEY = 'xioxMock.mismatch';
function storedMismatch(): string | null {
  try { return sessionStorage.getItem(MISMATCH_KEY); } catch { return null; }
}
let mismatch: string | null = storedMismatch();

type Args = Record<string, unknown> | undefined;
const section = (args: Args): SectionId => (args as { section: SectionId }).section;
const intent = (args: Args): AnyIntent => (args as { intent: AnyIntent }).intent;

/** Every command the page sent, in order (the smoke script reads it: what the page asked, not what it drew). */
const calls: { command: string; args: unknown }[] = [];

/** The next call of these commands fails, once, with this message (the smoke script drives the page's error handling with it). */
const failing = new Map<string, string>();
let held: { command: string; wait: Promise<void>; release: () => void } | null = null;

export async function answer(command: string, args?: Args): Promise<unknown> {
  calls.push({ command, args: structuredClone(args ?? null) });
  if (held?.command === command) await held.wait;
  const refusal = failing.get(command);
  if (refusal !== undefined) {
    failing.delete(command);
    throw { kind: 'failed', message: refusal };
  }
  switch (command) {
    case 'app_info': return { ...structuredClone((fixture as unknown as Fixture).app), ...(mismatch === null ? {} : { profileMismatch: mismatch }) };
    case 'about': return structuredClone((fixture as unknown as Fixture).about);
    case 'sentinel': return model.sentinel();
    case 'sentinel_set': return model.setSentinel((args as { settings: SentinelSettings }).settings);
    case 'autoclean_set': return model.setAutoClean((args as { chosen: AutoClean }).chosen);
    case 'confirmations': return model.confirmations();
    case 'confirmations_reset': return model.resetConfirmations();
    case 'show': return model.show(section(args));
    case 'cleanup': return model.intent('cleanup', intent(args));
    case 'registry': return model.intent('registry', intent(args));
    case 'developers': return model.intent('developers', intent(args));
    case 'storage': return model.intent('storage', intent(args));
    case 'programs': return model.intent('programs', intent(args));
    case 'developers_add_root': return model.view('developers');
    case 'save_report': return model.saveReport(section(args));
    default: throw { kind: 'failed', message: `unknown command ${command}` };
  }
}

let paused = false;
setInterval(() => { if (!paused) for (const view of model.tick()) emit(view); }, 200);

(window as unknown as { __xioxMock: unknown }).__xioxMock = {
  /** The commands received so far; `clearCalls` starts the list again. */
  calls,
  clearCalls(): void { calls.length = 0; },
  /** The next call of `command` fails once with `message`. */
  failNext(command: string, message: string): void { failing.set(command, message); },
  /** Hold a command response until the smoke test releases it. */
  holdCommand(command: string): void {
    held?.release();
    let release = (): void => {};
    const wait = new Promise<void>((resolve) => { release = () => resolve(); });
    held = { command, wait, release };
  },
  releaseCommand(): void {
    held?.release();
    held = null;
  },
  /** The smoke script holds the timer while it inspects a busy state. */
  pause(on: boolean): void { paused = on; },
  /** The next app info (the next page load) carries this profile warning; `null` removes it. */
  setMismatch(text: string | null): void {
    mismatch = text;
    try {
      if (text === null) sessionStorage.removeItem(MISMATCH_KEY); else sessionStorage.setItem(MISMATCH_KEY, text);
    } catch { /* no storage: the warning only lasts until the reload */ }
  },
  /** Edits a state of the working copy (a view Rust would not send); `go` then shows it. */
  patch(target: SectionId, state: string, fields: Partial<SectionView>): void {
    model.patch(target, state, fields);
  },
  go(target: SectionId, state: string): SectionView {
    const view = model.go(target, state);
    emit(view);
    return view;
  },
};
