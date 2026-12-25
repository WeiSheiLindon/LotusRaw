import { useEffect, useRef, type RefObject } from 'react';

const SETTLE_MS = 50;

// dnd-kit skips onDragEnd/onDragCancel when a touch is cancelled before the drag it just started has rendered.
export function useStuckDragRecovery(isDragging: RefObject<boolean>, reset: () => void) {
  const resetRef = useRef(reset);
  useEffect(() => {
    resetRef.current = reset;
  });

  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const recover = () => {
      if (!isDragging.current) return;
      document.dispatchEvent(new PointerEvent('pointercancel'));
      if (isDragging.current) resetRef.current();
    };
    const recoverSoon = (event: Event) => {
      if (!event.isTrusted && event.target === document) return;
      if (event instanceof PointerEvent && !event.isPrimary) return;
      clearTimeout(timer);
      timer = setTimeout(recover, SETTLE_MS);
    };
    const recoverNow = (event: PointerEvent) => {
      if (event.isPrimary) recover();
    };

    window.addEventListener('pointerup', recoverSoon, true);
    window.addEventListener('pointercancel', recoverSoon, true);
    window.addEventListener('pointerdown', recoverNow, true);
    return () => {
      clearTimeout(timer);
      window.removeEventListener('pointerup', recoverSoon, true);
      window.removeEventListener('pointercancel', recoverSoon, true);
      window.removeEventListener('pointerdown', recoverNow, true);
    };
  }, [isDragging]);
}
