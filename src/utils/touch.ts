import type { MouseEvent as ReactMouseEvent, PointerEvent as ReactPointerEvent } from 'react';

const DOUBLE_TAP_MS = 350;
const DOUBLE_TAP_DISTANCE = 24;

type TouchCapableEvent = UIEvent & {
  pointerType?: string;
  sourceCapabilities?: { firesTouchEvents: boolean } | null;
};

export const isFromTouch = (event: UIEvent) => {
  const { pointerType, sourceCapabilities } = event as TouchCapableEvent;
  return pointerType === 'touch' || !!sourceCapabilities?.firesTouchEvents;
};

let lastTap: { element: Element; time: number } | null = null;

const isSecondTap = (element: Element) => {
  const now = Date.now();
  const isSecond = lastTap?.element === element && now - lastTap.time < DOUBLE_TAP_MS;
  lastTap = isSecond ? null : { element, time: now };
  return isSecond;
};

/** Resets on click with a mouse. A finger has to double-tap, so a stray tap on a label changes nothing. */
export const resetOnTap = (reset: () => void) => ({
  onClick: (event: ReactMouseEvent) => {
    if (!isFromTouch(event.nativeEvent) || isSecondTap(event.currentTarget)) reset();
  },
});

let lastPress: { element: Element; time: number; x: number; y: number } | null = null;

/** Starts a drag, or resets on a double tap: browsers send no `dblclick` for touches a drag handler has taken over. */
export const dragOrReset =
  <T extends Element>(startDrag: (event: ReactPointerEvent<T>) => void, reset?: () => void) =>
  (event: ReactPointerEvent<T>) => {
    if (reset && event.pointerType === 'touch') {
      const press = { element: event.currentTarget, time: Date.now(), x: event.clientX, y: event.clientY };
      const isSecondPress =
        lastPress?.element === press.element &&
        press.time - lastPress.time < DOUBLE_TAP_MS &&
        Math.hypot(press.x - lastPress.x, press.y - lastPress.y) < DOUBLE_TAP_DISTANCE;
      lastPress = isSecondPress ? null : press;
      if (isSecondPress) {
        event.preventDefault();
        event.stopPropagation();
        reset();
        return;
      }
    }
    startDrag(event);
  };

/** Marks the area where taps only count for the element that is really under the finger. */
export const EXACT_TOUCH_AREA = { 'data-exact-touch': '' };

const isInExactArea = (element: Element) => !!element.closest('[data-exact-touch]');

/**
 * Chromium moves a touch that lands in empty space onto the nearest control, but still reports
 * where the finger really was. Inside an exact touch area, this hands the touch to the element
 * at that position instead. Range inputs handle touches natively, so `Slider` checks its own.
 */
export const installExactTouch = () => {
  let real: Element | null = null;

  const redirect = (event: MouseEvent | PointerEvent) => {
    if (!real || !event.isTrusted || !isFromTouch(event)) return;
    event.stopImmediatePropagation();
    if (event.type !== 'pointerdown') event.preventDefault();
    if (event.type === 'mousedown') {
      const focused = document.activeElement;
      if (focused instanceof HTMLElement && !focused.contains(real)) focused.blur();
    }
    if (real.isConnected) real.dispatchEvent(new (event.constructor as typeof MouseEvent)(event.type, event));
  };

  window.addEventListener(
    'pointerdown',
    (event) => {
      if (!event.isTrusted || !event.isPrimary) return;
      real = null;
      const target = event.target;
      if (event.pointerType !== 'touch' || !(target instanceof Element)) return;
      if (target instanceof HTMLInputElement && target.type === 'range') return;
      const hit = document.elementFromPoint(event.clientX, event.clientY);
      if (!hit || target.contains(hit) || !(isInExactArea(target) || isInExactArea(hit))) return;
      real = hit;
      redirect(event);
    },
    true,
  );
  for (const type of ['mousedown', 'mouseup', 'click', 'dblclick', 'contextmenu'] as const) {
    window.addEventListener(type, redirect, true);
  }
  for (const type of ['touchstart', 'touchmove', 'touchend'] as const) {
    window.addEventListener(
      type,
      (event) => {
        if (real) event.stopImmediatePropagation();
      },
      { capture: true, passive: true },
    );
  }
};
