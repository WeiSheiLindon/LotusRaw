import { platform } from '@tauri-apps/plugin-os';

const detectAndroid = () => {
  try {
    return platform() === 'android';
  } catch (_error) {
    return false;
  }
};

export const IS_ANDROID = detectAndroid();

// The Android app is built without the video editor.
export const HAS_VIDEO = !IS_ANDROID;
