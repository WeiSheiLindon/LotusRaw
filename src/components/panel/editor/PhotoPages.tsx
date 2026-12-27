import { useEffect, useRef } from 'react';
import clsx from 'clsx';
import { useProcessStore } from '../../../store/useProcessStore';
import { globalImageCache } from '../../../utils/ImageLRUCache';
import { requestThumbnails } from '../../../utils/thumbnails';

interface PhotoPagesProps {
  coverPath: string | null;
  isCoverFading: boolean;
  previousPath: string | null;
  nextPath: string | null;
  backgroundClassName: string;
}

interface PhotoPageProps {
  path: string;
  left: string;
  isCover: boolean;
  isFading: boolean;
  backgroundClassName: string;
}

function PhotoPage({ path, left, isCover, isFading, backgroundClassName }: PhotoPageProps) {
  const thumbnail = useProcessStore((state) => state.mediumThumbnails[path] || state.thumbnails[path]);
  const url = globalImageCache.peek(path)?.finalPreviewUrl || thumbnail;
  // On top of the editor, the picture must not change or load again.
  const shownUrlRef = useRef(url);
  if (!isCover || !shownUrlRef.current) shownUrlRef.current = url;

  return (
    <div
      className={clsx('absolute inset-y-0 w-full pointer-events-none', backgroundClassName, isCover && 'z-60')}
      data-photo-page={isCover ? 'cover' : 'neighbor'}
      style={{ left, opacity: isFading ? 0 : 1, transition: isFading ? 'opacity 150ms ease-out' : 'none' }}
    >
      {shownUrlRef.current && (
        <img
          alt=""
          className="absolute inset-0 w-full h-full object-contain"
          decoding="sync"
          draggable={false}
          src={shownUrlRef.current}
        />
      )}
    </div>
  );
}

/** The photos before and after the open one, just outside the screen, and the one paged to while it loads. */
export default function PhotoPages({
  coverPath,
  isCoverFading,
  previousPath,
  nextPath,
  backgroundClassName,
}: PhotoPagesProps) {
  useEffect(() => {
    requestThumbnails([nextPath, previousPath].filter((path) => path !== null));
  }, [nextPath, previousPath]);

  const pages = [
    { path: previousPath, left: '-100%' },
    { path: coverPath, left: '0' },
    { path: nextPath, left: '100%' },
  ];
  return pages.map(
    ({ path, left }) =>
      path && (
        <PhotoPage
          key={path}
          path={path}
          left={left}
          isCover={path === coverPath}
          isFading={path === coverPath && isCoverFading}
          backgroundClassName={backgroundClassName}
        />
      ),
  );
}
