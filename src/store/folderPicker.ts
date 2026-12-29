import { create } from 'zustand';
import { invoke } from '@tauri-apps/api/core';
import { Invokes } from '../types/invokes';

interface FolderPickerRequest {
  initialPath?: string | null;
  answer(path: string | null): void;
}

export const useFolderPicker = create<{ request: FolderPickerRequest | null }>(() => ({ request: null }));

/** Shows the app's own folder browser. Returns the folder's path, or null if the user cancelled. */
export const pickAndroidFolder = async (initialPath?: string | null): Promise<string | null> => {
  await invoke(Invokes.RequestStorageAccess);
  useFolderPicker.getState().request?.answer(null);
  return new Promise((resolve) => {
    const answer = (path: string | null) => {
      useFolderPicker.setState({ request: null });
      resolve(path);
    };
    useFolderPicker.setState({ request: { initialPath, answer } });
  });
};
