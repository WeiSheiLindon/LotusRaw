import { invoke } from '@tauri-apps/api/core';
import { Invokes } from '../types/invokes';

/** Calls back once the current state has been on the screen for a frame. Returns how to cancel that. */
export const afterShownFrame = (callback: () => void) => {
  let request = requestAnimationFrame(() => {
    request = requestAnimationFrame(callback);
  });
  return () => cancelAnimationFrame(request);
};

/** The next photo is opened within this time after a page landed. Background work waits for it. */
const RESUME_DELAY_MS = 200;
let resumeTimer: ReturnType<typeof setTimeout> | undefined;

/** Tells the backend that photos are moving, so it leaves the processor to the screen. */
export const setSwiping = (isSwiping: boolean) => {
  clearTimeout(resumeTimer);
  const send = () => {
    invoke(Invokes.SetSwiping, { active: isSwiping }).catch((err) => console.warn('Failed to report the swipe:', err));
  };
  if (isSwiping) send();
  else resumeTimer = setTimeout(send, RESUME_DELAY_MS);
};
