import { type RefObject, useCallback, useEffect, useRef, useState } from 'react';
import { flushSync } from 'react-dom';
import { createStore, useStore, type StoreApi } from 'zustand';
import { setOpeningPhoto } from '../store/useEditorStore';
import { decodeImage } from '../utils/decodeImage';
import { afterShownFrame, setSwiping } from '../utils/swiping';

type PageStep = -1 | 0 | 1;

interface PhotoPagerOptions {
  /** The photo open in the editor. */
  path: string | null;
  isEnabled: boolean;
  /** Holds the open photo with its neighbors on either side, each as wide as the track. */
  trackRef: RefObject<HTMLDivElement | null>;
  getAdjacentPhoto(path: string, direction: number): string | null;
  onOpenPhoto(path: string): void;
}

/** The photo paged to, which covers the editor until that has rendered it. */
export type PhotoCover = StoreApi<{ path: string | null; isFading: boolean }>;

interface Drag {
  pointerId: number;
  startX: number;
  startY: number;
  baseOffset: number;
  isPaging: boolean;
  samples: Array<{ x: number; time: number }>;
}

const DRAG_SLOP_PX = 8;
const FLICK_SPEED = 0.3; // px per ms
const FLICK_WINDOW_MS = 100;
const EDGE_RESISTANCE = 0.3;
const MIN_SETTLE_MS = 140;
const MAX_SETTLE_MS = 280;
const PREVIEW_FADE_MS = 150;
const OPEN_TIMEOUT_MS = 4000;

const addSample = (samples: Drag['samples'], event: React.PointerEvent) => {
  samples.push({ x: event.clientX, time: event.timeStamp });
  // The last sample before the window tells where the finger was when it began.
  while (samples.length > 2 && event.timeStamp - samples[1].time > FLICK_WINDOW_MS) samples.shift();
};

/**
 * Pages through photos like a gallery: the photo follows the finger with the next one attached to its edge. The photo
 * paged to (the cover) stays on top until the editor has rendered it, so paging never waits for a photo to load.
 */
export const usePhotoPager = (options: PhotoPagerOptions) => {
  const { trackRef } = options;
  // Not subscribed to here: only the pages have to change when a page lands, not the whole editor.
  const [cover] = useState<PhotoCover>(() => createStore(() => ({ path: null, isFading: false })));

  const latest = useRef(options);
  latest.current = options;

  const cancelOpeningRef = useRef<(() => void) | null>(null);
  const dragRef = useRef<Drag | null>(null);
  const settleRef = useRef<{ step: PageStep; timer: ReturnType<typeof setTimeout> } | null>(null);
  const suppressClickRef = useRef(false);

  const move = useCallback(
    (offset: number, durationMs = 0) => {
      const track = trackRef.current;
      if (!track) return;
      track.style.transition = durationMs > 0 ? `transform ${durationMs}ms cubic-bezier(0.2, 0.7, 0.3, 1)` : 'none';
      track.style.transform = offset === 0 && durationMs === 0 ? '' : `translate3d(${offset}px, 0, 0)`;
    },
    [trackRef],
  );

  const getCenter = useCallback(() => cover.getState().path ?? latest.current.path, [cover]);

  const neighbor = useCallback(
    (step: PageStep) => {
      const center = getCenter();
      return step !== 0 && center && latest.current.isEnabled ? latest.current.getAdjacentPhoto(center, step) : null;
    },
    [getCenter],
  );

  /** Makes a neighbor the center page. The caller moves the track in the same frame, so nothing jumps. */
  const turnPage = useCallback(
    (step: PageStep) => {
      const target = neighbor(step);
      if (!target) return;
      flushSync(() => cover.setState({ path: target, isFading: false }));
    },
    [cover, neighbor],
  );

  const openCenter = useCallback(() => {
    cancelOpeningRef.current = null;
    setOpeningPhoto(null);
    const center = getCenter();
    if (center && center !== latest.current.path) latest.current.onOpenPhoto(center);
  }, [getCenter]);

  const settle = useCallback(
    (offset: number, step: PageStep, speed: number) => {
      const width = trackRef.current?.clientWidth ?? 0;
      const target = -step * width;
      const distance = Math.abs(target - offset);
      const duration = Math.min(MAX_SETTLE_MS, Math.max(MIN_SETTLE_MS, (2 * distance) / Math.max(speed, 0.01)));
      move(target, duration);
      // Edits made while the page still turns must not reach the photo being left.
      const turningTo = neighbor(step) ?? getCenter();
      if (turningTo !== latest.current.path) setOpeningPhoto(turningTo);
      const timer = setTimeout(() => {
        settleRef.current = null;
        turnPage(step);
        move(0);
        // Opening a photo is a lot of work, so the landed page is shown first. Another swipe starting by then
        // postpones it until that one lands.
        cancelOpeningRef.current = afterShownFrame(openCenter);
        setSwiping(false);
      }, duration + 16);
      settleRef.current = { step, timer };
    },
    [getCenter, move, neighbor, openCenter, trackRef, turnPage],
  );

  /** `canPage` is false when a drag should pan the photo instead. */
  const start = useCallback(
    (event: PointerEvent | React.PointerEvent, canPage: boolean) => {
      if (dragRef.current) {
        // A second finger starts a pinch, unless the photos are already moving.
        if (!dragRef.current.isPaging) dragRef.current = null;
        return;
      }
      suppressClickRef.current = false;
      const isMoving = settleRef.current !== null;
      if (!isMoving && !(canPage && latest.current.isEnabled)) return;

      let baseOffset = 0;
      if (settleRef.current && trackRef.current) {
        clearTimeout(settleRef.current.timer);
        settleRef.current = null;
        baseOffset = new DOMMatrixReadOnly(getComputedStyle(trackRef.current).transform).m41;
        move(baseOffset);
      }
      dragRef.current = {
        pointerId: event.pointerId,
        startX: event.clientX,
        startY: event.clientY,
        baseOffset,
        isPaging: isMoving,
        samples: [{ x: event.clientX, time: event.timeStamp }],
      };
    },
    [move, trackRef],
  );

  /** Returns whether the pager uses this movement. */
  const drag = useCallback(
    (event: React.PointerEvent<HTMLElement>) => {
      const current = dragRef.current;
      if (!current) return false;
      if (event.pointerId !== current.pointerId) return current.isPaging;

      if (!current.isPaging) {
        const dx = Math.abs(event.clientX - current.startX);
        const dy = Math.abs(event.clientY - current.startY);
        if (Math.max(dx, dy) < DRAG_SLOP_PX) return true;
        if (dy >= dx) {
          dragRef.current = null;
          return false;
        }
        current.isPaging = true;
        cancelOpeningRef.current?.();
        cancelOpeningRef.current = null;
        setSwiping(true);
        // Only the slop is left out: a quick flick can arrive as a single large movement.
        current.startX += Math.sign(event.clientX - current.startX) * DRAG_SLOP_PX;
        event.currentTarget.setPointerCapture(event.pointerId);
      }

      addSample(current.samples, event);

      const width = trackRef.current?.clientWidth ?? 0;
      let offset = current.baseOffset + event.clientX - current.startX;
      const passed: PageStep = offset <= -width ? 1 : offset >= width ? -1 : 0;
      if (width > 0 && passed !== 0 && neighbor(passed)) {
        turnPage(passed);
        current.baseOffset += passed * width;
        offset += passed * width;
      }
      move(neighbor(offset < 0 ? 1 : -1) ? offset : offset * EDGE_RESISTANCE);
      return true;
    },
    [move, neighbor, trackRef, turnPage],
  );

  /** Returns whether the pager used this gesture. */
  const end = useCallback(
    (event: React.PointerEvent<HTMLElement>) => {
      const current = dragRef.current;
      if (!current) return false;
      if (event.pointerId !== current.pointerId) return current.isPaging;
      dragRef.current = null;
      if (!current.isPaging) return false;
      suppressClickRef.current = true;

      const isCancelled = event.type === 'pointercancel';
      if (!isCancelled) addSample(current.samples, event);

      const width = trackRef.current?.clientWidth ?? 0;
      const first = current.samples[0];
      const last = current.samples[current.samples.length - 1];
      const elapsed = last.time - first.time;
      const velocity = elapsed > 0 && !isCancelled ? (last.x - first.x) / elapsed : 0;

      const offset = current.baseOffset + last.x - current.startX;
      const isFlick = Math.abs(velocity) > FLICK_SPEED;
      const turns = isFlick ? velocity * offset > 0 : Math.abs(offset) > width / 2;
      const step: PageStep = turns ? (offset < 0 ? 1 : -1) : 0;
      const canTurn = neighbor(step) !== null;
      const shownOffset = neighbor(offset < 0 ? 1 : -1) ? offset : offset * EDGE_RESISTANCE;
      settle(shownOffset, canTurn ? step : 0, Math.abs(velocity) || 1.5);
      return true;
    },
    [neighbor, settle, trackRef],
  );

  const isPaging = useCallback(() => !!dragRef.current?.isPaging, []);
  const shouldSuppressClick = useCallback(() => suppressClickRef.current, []);

  useEffect(
    () => () => {
      if (!settleRef.current && !dragRef.current?.isPaging && !cancelOpeningRef.current) return;
      if (settleRef.current) clearTimeout(settleRef.current.timer);
      cancelOpeningRef.current?.();
      setSwiping(false);
      setOpeningPhoto(null);
    },
    [],
  );

  const uncover = useCallback(() => {
    if (cover.getState().path === latest.current.path) cover.setState({ path: null });
  }, [cover]);

  return {
    cover,
    start,
    drag,
    end,
    isPaging,
    shouldSuppressClick,
    uncover,
  };
};

/** Takes the cover away once the editor shows the same photo. `previewUrl` is its rendered preview, once there is one. */
export const usePhotoCover = (cover: PhotoCover, path: string | null, previewUrl: string | null) => {
  const { path: coverPath, isFading } = useStore(cover);
  const isOpen = coverPath !== null && coverPath === path;

  useEffect(() => {
    if (!isOpen || !previewUrl) return;
    const timers: Array<ReturnType<typeof setTimeout>> = [];
    let isCurrent = true;
    void decodeImage(previewUrl).then(() => {
      if (!isCurrent) return;
      // The editor fades its own preview in under the cover first.
      timers.push(setTimeout(() => cover.setState({ isFading: true }), 2 * PREVIEW_FADE_MS));
      timers.push(setTimeout(() => cover.setState({ path: null }), 3 * PREVIEW_FADE_MS));
    });
    return () => {
      isCurrent = false;
      timers.forEach(clearTimeout);
      cover.setState({ isFading: false });
    };
  }, [cover, isOpen, previewUrl]);

  // The photo paged to couldn't be opened, or another one was opened in some other way.
  const openedCoverRef = useRef<string | null>(null);
  useEffect(() => {
    const wasOpen = coverPath !== null && openedCoverRef.current === coverPath;
    openedCoverRef.current = isOpen ? coverPath : null;
    if (coverPath === null || isOpen) return;
    const timer = setTimeout(() => cover.setState({ path: null }), wasOpen ? 0 : OPEN_TIMEOUT_MS);
    return () => clearTimeout(timer);
  }, [cover, coverPath, isOpen]);

  return { coverPath, isFading };
};
