import { useEffect } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useEditorStore } from '../store/useEditorStore';
import { useSettingsStore } from '../store/useSettingsStore';
import { useUIStore } from '../store/useUIStore';
import { Invokes } from '../types/invokes';
import { DEFAULT_HIDDEN_SYSTEM_BARS } from '../types/settings';

/** Hides Android's status and navigation bars in the editor, as chosen in the settings. */
export function useEditorSystemBars() {
  const isAndroid = useSettingsStore((state) => state.osPlatform === 'android');
  const hiddenBars = useSettingsStore((state) => state.appSettings?.editorHiddenSystemBars);
  const inEditor = useUIStore((state) => state.activeView === 'editor' && !state.isSettingsOpen);
  const hasPhoto = useEditorStore((state) => !!state.selectedImage);
  const editing = inEditor && hasPhoto;

  useEffect(() => {
    if (!isAndroid) return;
    const hidden = hiddenBars ?? DEFAULT_HIDDEN_SYSTEM_BARS;
    invoke(Invokes.SetEditorSystemBars, {
      editing,
      hideStatusBar: hidden === 'both' || hidden === 'status',
      hideNavigationBar: hidden === 'both' || hidden === 'navigation',
    }).catch((err) => console.error('Failed to update the system bars:', err));
  }, [isAndroid, editing, hiddenBars]);
}
