import { type RefObject, useCallback, useEffect, useRef, useState } from 'react';
import { flushSync } from 'react-dom';
import { setOpeningPhoto } from '../store/useEditorStore';
import { decodeImage } from '../utils/decodeImage';

type PageStep = -1 | 0 | 1;

interface PhotoPagerOptions {
  /** The photo open in the editor. */
  path: string | null;
  /** Its rendered preview, once there is one. */
  previewUrl: string | null;
  isEnabled: boolean;
  /** Holds the open photo with its neighbors on either side, each as wide as the track. */
  trackRef: RefObject<HTMLDivElement | null>;
  getAdjacentPhoto(path: string, direction: number): string | null;
  onOpenPhoto(path: string): void;
}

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
 * paged to (`coverPath`) stays on top until the editor has rendered it, so paging never waits for a photo to load.
 */
export const usePhotoPager = (options: PhotoPagerOptions) => {
  const { path, previewUrl, isEnabled, trackRef, getAdjacentPhoto } = options;
  const [coverPath, setCoverPath] = useState<string | null>(null);
  const [isCoverFading, setIsCoverFading] = useState(false);

  const centerPath = coverPath ?? path;
  const previousPath = isEnabled && centerPath ? getAdjacentPhoto(centerPath, -1) : null;
  const nextPath = isEnabled && centerPath ? getAdjacentPhoto(centerPath, 1) : null;

  // The pointer handlers need the pages of the last render, also right after `flushSync`.
  const latest = useRef({ ...options, centerPath, previousPath, nextPath });
  latest.current = { ...options, centerPath, previousPath, nextPath };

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

  const neighbor = (step: PageStep) =>
    step === 1 ? latest.current.nextPath : step === -1 ? latest.current.previousPath : null;

  /** Makes a neighbor the center page. The caller moves the track in the same frame, so nothing jumps. */
  const turnPage = useCallback((step: PageStep) => {
    const target = neighbor(step);
    if (!target) return;
    flushSync(() => {
      setIsCoverFading(false);
      setCoverPath(target);
    });
  }, []);

  const settle = useCallback(
    (offset: number, step: PageStep, speed: number) => {
      const width = trackRef.current?.clientWidth ?? 0;
      const target = -step * width;
      const distance = Math.abs(target - offset);
      const duration = Math.min(MAX_SETTLE_MS, Math.max(MIN_SETTLE_MS, (2 * distance) / Math.max(speed, 0.01)));
      move(target, duration);
      // Edits made while the page still turns must not reach the photo being left.
      const turningTo = neighbor(step) ?? latest.current.centerPath;
      if (turningTo !== latest.current.path) setOpeningPhoto(turningTo);
      const timer = setTimeout(() => {
        settleRef.current = null;
        turnPage(step);
        move(0);
        const { centerPath: center, path: open, onOpenPhoto } = latest.current;
        setOpeningPhoto(null);
        if (center && center !== open) onOpenPhoto(center);
      }, duration + 16);
      settleRef.current = { step, timer };
    },
    [move, trackRef, turnPage],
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
    [move, trackRef, turnPage],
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
    [settle, trackRef],
  );

  const isPaging = useCallback(() => !!dragRef.current?.isPaging, []);
  const shouldSuppressClick = useCallback(() => suppressClickRef.current, []);

  const isOpen = coverPath !== null && coverPath === path;
  useEffect(() => {
    if (!isOpen || !previewUrl) return;
    const timers: Array<ReturnType<typeof setTimeout>> = [];
    let isCurrent = true;
    void decodeImage(previewUrl).then(() => {
      if (!isCurrent) return;
      // The editor fades its own preview in under the cover first.
      timers.push(setTimeout(() => setIsCoverFading(true), 2 * PREVIEW_FADE_MS));
      timers.push(setTimeout(() => setCoverPath(null), 3 * PREVIEW_FADE_MS));
    });
    return () => {
      isCurrent = false;
      timers.forEach(clearTimeout);
      setIsCoverFading(false);
    };
  }, [isOpen, previewUrl]);

  // The photo paged to couldn't be opened, or another one was opened in some other way.
  const openedCoverRef = useRef<string | null>(null);
  useEffect(() => {
    const wasOpen = coverPath !== null && openedCoverRef.current === coverPath;
    openedCoverRef.current = isOpen ? coverPath : null;
    if (coverPath === null || isOpen) return;
    const timer = setTimeout(() => setCoverPath(null), wasOpen ? 0 : OPEN_TIMEOUT_MS);
    return () => clearTimeout(timer);
  }, [coverPath, isOpen]);

  useEffect(
    () => () => {
      if (!settleRef.current && !dragRef.current?.isPaging) return;
      if (settleRef.current) clearTimeout(settleRef.current.timer);
      setOpeningPhoto(null);
    },
    [],
  );

  const uncover = useCallback(() => setCoverPath((cover) => (cover === latest.current.path ? null : cover)), []);

  return {
    coverPath,
    isCoverFading,
    previousPath,
    nextPath,
    start,
    drag,
    end,
    isPaging,
    shouldSuppressClick,
    uncover,
  };
};
