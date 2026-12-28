import { memo, useEffect, useRef, useState } from 'react';
import clsx from 'clsx';
import { usePhotoCover, type PhotoCover } from '../../../hooks/usePhotoPager';
import { useProcessStore } from '../../../store/useProcessStore';
import { decodeImage } from '../../../utils/decodeImage';
import { globalImageCache } from '../../../utils/ImageLRUCache';
import { afterShownFrame } from '../../../utils/swiping';
import { requestThumbnails } from '../../../utils/thumbnails';

interface PhotoPagesProps {
  cover: PhotoCover;
  /** The photo open in the editor. */
  path: string | null;
  /** Its rendered preview, once there is one. */
  previewUrl: string | null;
  isEnabled: boolean;
  getAdjacentPhoto(path: string, direction: number): string | null;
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
  const shownUrl = shownUrlRef.current;

  const decodeAhead = !isCover;
  useEffect(() => {
    if (decodeAhead) void decodeImage(shownUrl);
  }, [decodeAhead, shownUrl]);

  return (
    <div
      className={clsx('absolute inset-y-0 w-full pointer-events-none', backgroundClassName, isCover && 'z-60')}
      data-photo-page={isCover ? 'cover' : 'neighbor'}
      style={{
        left,
        opacity: isFading ? 0 : 1,
        transition: isFading ? 'opacity 150ms ease-out' : 'none',
      }}
    >
      {shownUrl && (
        <img
          alt=""
          className="absolute inset-0 w-full h-full object-contain"
          // `sync` holds the screen's next frame back until the picture is decoded.
          decoding={decodeAhead ? 'async' : 'sync'}
          draggable={false}
          src={shownUrl}
        />
      )}
    </div>
  );
}

/** The photos before and after the open one, just outside the screen, and the one paged to while it loads. */
function PhotoPages({ cover, path, previewUrl, isEnabled, getAdjacentPhoto, backgroundClassName }: PhotoPagesProps) {
  const { coverPath, isFading } = usePhotoCover(cover, path, previewUrl);
  const center = coverPath ?? path;
  const previousPath = isEnabled && center ? getAdjacentPhoto(center, -1) : null;
  const nextPath = isEnabled && center ? getAdjacentPhoto(center, 1) : null;

  // The photos further on are added after the frame in which a page lands.
  const [settledCenter, setSettledCenter] = useState(center);
  const isLanding = settledCenter !== center;
  useEffect(() => afterShownFrame(() => setSettledCenter(center)), [center]);

  useEffect(() => {
    if (!isLanding) requestThumbnails([nextPath, previousPath].filter((path) => path !== null));
  }, [isLanding, nextPath, previousPath]);

  const mountedRef = useRef<Array<string | null>>([]);
  const pages = [
    { path: previousPath, left: '-100%' },
    { path: coverPath, left: '0' },
    { path: nextPath, left: '100%' },
  ].filter((page) => page.path && (!isLanding || page.path === coverPath || mountedRef.current.includes(page.path)));
  useEffect(() => {
    mountedRef.current = pages.map((page) => page.path);
  });

  return pages.map(
    ({ path, left }) =>
      path && (
        <PhotoPage
          key={path}
          path={path}
          left={left}
          isCover={path === coverPath}
          isFading={path === coverPath && isFading}
          backgroundClassName={backgroundClassName}
        />
      ),
  );
}

export default memo(PhotoPages);
