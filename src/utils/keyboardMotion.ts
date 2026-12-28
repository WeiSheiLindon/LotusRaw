/** Everything that makes room for the on-screen keyboard moves for this long, about as fast as the keyboard itself. */
export const KEYBOARD_MOTION_MS = 400;
export const KEYBOARD_MOTION_EASING = 'cubic-bezier(0.33, 1, 0.68, 1)';

const FIELD_MARGIN = 24;
const MAX_FRAME_MS = 34;

const easeOut = (progress: number) => 1 - (1 - progress) ** 3;

const findScroller = (field: Element) => {
  for (let element = field.parentElement; element; element = element.parentElement) {
    if (/auto|scroll/.test(getComputedStyle(element).overflowY) && element.scrollHeight > element.clientHeight) {
      return element;
    }
  }
  return null;
};

/**
 * Scrolls a text field out from behind the keyboard. The WebView also jumps to the field by itself, which this
 * overrides by setting the position on every frame. A touch hands the scrolling back to the user.
 */
export const glideToField = (field: Element) => {
  const scroller = findScroller(field);
  if (!scroller) {
    const timer = setTimeout(() => field.scrollIntoView({ block: 'nearest' }), KEYBOARD_MOTION_MS);
    return () => clearTimeout(timer);
  }

  const from = scroller.scrollTop;
  let elapsed = 0;
  let lastFrame: number | null = null;
  let frame = 0;

  const stop = () => {
    cancelAnimationFrame(frame);
    window.removeEventListener('pointerdown', stop, true);
  };
  const step = (now: number) => {
    if (!field.isConnected) return stop();
    // Resizing the page can hold up a frame. The motion then continues where it was instead of jumping ahead.
    elapsed += Math.min(now - (lastFrame ?? now), MAX_FRAME_MS);
    lastFrame = now;
    const progress = Math.min(elapsed / KEYBOARD_MOTION_MS, 1);
    // Measured on every frame, as the panel can still be changing its height.
    const rect = field.getBoundingClientRect();
    const top = rect.top - scroller.getBoundingClientRect().top + scroller.scrollTop;
    const lowest = top + rect.height + FIELD_MARGIN - scroller.clientHeight;
    const target = Math.max(0, Math.min(Math.max(from, lowest), top - FIELD_MARGIN));
    scroller.scrollTop = from + (target - from) * easeOut(progress);
    if (progress < 1) frame = requestAnimationFrame(step);
    else stop();
  };

  window.addEventListener('pointerdown', stop, true);
  frame = requestAnimationFrame(step);
  return stop;
};
