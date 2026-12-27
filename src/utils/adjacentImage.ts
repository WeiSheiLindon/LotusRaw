import type { ImageFile } from '../types/library';
import { canOpenInEditor } from '../store/videoIntegration';

/** The next (1) or previous (-1) photo in the list that the editor can open. */
export const adjacentImagePath = (list: ImageFile[], currentPath: string, direction: number, wrap: boolean) => {
  const listIndex = list.findIndex((image) => image.path === currentPath);
  const currentIndex = listIndex === -1 && direction < 0 ? 0 : listIndex;
  for (let step = 1; step < list.length; step++) {
    const index = currentIndex + direction * step;
    if (!wrap && (index < 0 || index >= list.length)) return null;
    const { path } = list[(index + list.length * step) % list.length];
    if (canOpenInEditor(path)) return path;
  }
  return null;
};
