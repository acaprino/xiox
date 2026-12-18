// Small hooks of the screens that draw nothing: the controller as a store, a wait that a quick answer never shows, and the room the
// list has.
import { createContext, useContext, useEffect, useState, useSyncExternalStore } from 'react';
import { useMedia } from '@acaprino/sigrid';
import type { Controller } from '../controller.ts';
import { inspectorKind, listRoom, type ListRoom } from '../policy.ts';
import type { SectionView } from '../types.ts';

export const ControllerContext = createContext<Controller | null>(null);

/** The controller of the window, and a render whenever its state changes. */
export function useController(): Controller {
  const controller = useContext(ControllerContext);
  if (controller === null) throw new Error('outside the window of Xiox');
  useSyncExternalStore(controller.subscribe, controller.snapshot);
  return controller;
}

/** How long a wait is hidden before it is shown: an answer that comes at once never flashes a loading state. */
export const LOADING_DELAY_MS = 300;

/** True once `active` has held for `ms`; false as soon as it does not. */
export function useAfter(active: boolean, ms: number = LOADING_DELAY_MS): boolean {
  const [late, setLate] = useState(false);
  useEffect(() => {
    if (!active) { setLate(false); return; }
    const timer = setTimeout(() => setLate(true), ms);
    return () => clearTimeout(timer);
  }, [active, ms]);
  return active && late;
}

/**
 * The room the list has (`policy.ts`, `listRoom`): the list is narrow, not the window, where the inspector docks beside it (from
 * 1000px) and takes its width. The list and the tools of its header read the same answer.
 */
export function useListRoom(c: Controller, view: SectionView): ListRoom {
  const roomy = useMedia('(width >= 620px)');
  const docks = useMedia('(width >= 1000px)');
  const roomyBeside = useMedia('(width >= 1200px)');
  const widest = useMedia('(width >= 1440px)');
  return listRoom({ roomy, docks, roomyBeside, widest }, inspectorKind(c.ui.inspector, view, c.app?.profileMismatch ?? null) !== null);
}
