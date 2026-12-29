import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import {
  ArrowDownAZ,
  ArrowDownZA,
  ArrowLeft,
  ChevronRight,
  Folder,
  FolderPlus,
  HardDrive,
  LoaderCircle,
  RefreshCw,
  Search,
  Smartphone,
  Square,
  SquareCheck,
  X,
} from 'lucide-react';
import clsx from 'clsx';
import { useTranslation } from 'react-i18next';
import { toast } from 'react-toastify';
import { useFolderPicker } from '../../store/folderPicker';
import { useModalGate } from '../../store/useUIStore';
import { Invokes } from '../../types/invokes';
import { TextColors, TextVariants } from '../../types/typography';
import { modalRoot } from '../../utils/modalRoot';
import Button from '../ui/Button';
import Text from '../ui/Text';
import CreateFolderModal from './CreateFolderModal';

interface Volume {
  path: string;
  label: string;
  isPrimary: boolean;
}

interface FolderEntry {
  path: string;
  name: string;
  /** Photos directly in the folder, null if it wasn't read yet. */
  photos: number | null;
  folders: number;
}

interface FolderContent {
  photos: number | null;
  folders: FolderEntry[];
}

interface Places {
  volumes: Volume[];
  /** The top-level folders that are searched. */
  homes: string[];
}

const LAST_PLACE_KEY = 'folderPicker.lastPlace';
const DESCENDING_KEY = 'folderPicker.descending';
const SEARCH_DELAY_MS = 120;

const parentOf = (path: string) => path.slice(0, path.lastIndexOf('/'));
const isInside = (path: string, folder: string) => path === folder || path.startsWith(`${folder}/`);
const byName = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' });
const sortByName = (folders: FolderEntry[], isDescending: boolean) => {
  const sorted = [...folders].sort((a, b) => byName.compare(a.name, b.name));
  return isDescending ? sorted.reverse() : sorted;
};

const ICON_BUTTON =
  'shrink-0 flex items-center justify-center w-11 h-11 rounded-md text-text-secondary active:bg-surface disabled:opacity-40';

function FolderPicker({ initialPath, onAnswer }: { initialPath?: string | null; onAnswer(path: string | null): void }) {
  const { t } = useTranslation();
  const [{ volumes, homes }, setPlaces] = useState<Places>({ volumes: [], homes: [] });
  const [path, setPath] = useState<string | null>(null);
  const [content, setContent] = useState<FolderContent | null>(null);
  const [query, setQuery] = useState('');
  const [results, setResults] = useState<FolderEntry[] | null>(null);
  const [checked, setChecked] = useState<number | null>(null);
  const [isRescanning, setIsRescanning] = useState(false);
  const [isNaming, setIsNaming] = useState(false);
  const [isDescending, setIsDescending] = useState(() => localStorage.getItem(DESCENDING_KEY) === '1');
  const currentPath = useRef<string | null>(null);
  const crumbs = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLDivElement>(null);
  /** Where each folder's list was scrolled to, for coming back to it. */
  const scrollPositions = useRef(new Map<string, number>());

  const load = useCallback(async (folder: string) => {
    const isCurrent = () => currentPath.current === folder;
    // Reading a large folder on a memory card takes a moment, so show what is known about it first.
    void invoke<FolderContent>(Invokes.KnownFolder, { path: folder }).then((known) => {
      if (known.photos !== null && isCurrent()) setContent((current) => current ?? known);
    });
    const found = await invoke<FolderContent>(Invokes.BrowseFolder, { path: folder });
    if (isCurrent()) setContent(found);
  }, []);

  /** Shows what the scan found out about the folders in the list. */
  const updateCounts = useCallback(async () => {
    const folder = currentPath.current;
    if (!folder) return;
    const known = await invoke<FolderContent>(Invokes.KnownFolder, { path: folder });
    if (currentPath.current !== folder) return;
    const entries = new Map(known.folders.map((entry) => [entry.path, entry]));
    setContent((current) => {
      if (!current) return current;
      const folders = current.folders.map((entry) => entries.get(entry.path) ?? entry);
      const isSame = folders.every(
        (entry, index) =>
          entry.photos === current.folders[index].photos && entry.folders === current.folders[index].folders,
      );
      return isSame ? current : { ...current, folders };
    });
  }, []);

  const show = useCallback(
    (folder: string) => {
      if (currentPath.current && list.current) {
        scrollPositions.current.set(currentPath.current, list.current.scrollTop);
      }
      currentPath.current = folder;
      setPath(folder);
      setContent(null);
      setQuery('');
      setResults(null);
      load(folder).catch((error) => toast.error(String(error)));
    },
    [load],
  );

  const startScan = useCallback(() => {
    setChecked(0);
    return invoke<Places>(Invokes.StartFolderScan).then(
      (places) => {
        setPlaces(places);
        return places.volumes;
      },
      (error) => {
        setChecked(null);
        toast.error(String(error));
        return [];
      },
    );
  }, []);

  useEffect(() => {
    let isClosed = false;
    void startScan().then(async (found) => {
      if (isClosed || found.length === 0) return;
      const places = [initialPath, localStorage.getItem(LAST_PLACE_KEY)];
      for (const place of places) {
        if (!place || !found.some((volume) => isInside(place, volume.path))) continue;
        const exists = await invoke(Invokes.BrowseFolder, { path: place }).then(
          () => true,
          () => false,
        );
        if (isClosed) return;
        if (exists) return show(place);
      }
      show((found.find((volume) => volume.isPrimary) ?? found[0]).path);
    });

    // Folders can change while another app is in front.
    const onVisible = () => {
      if (document.visibilityState !== 'visible') return;
      void startScan();
      if (currentPath.current) load(currentPath.current).catch(() => {});
    };
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      isClosed = true;
      currentPath.current = null;
      document.removeEventListener('visibilitychange', onVisible);
      void invoke(Invokes.StopFolderScan);
    };
  }, [initialPath, load, show, startScan]);

  const search = useCallback(async (text: string) => {
    const found = await invoke<FolderEntry[]>(Invokes.SearchFolders, { query: text });
    setQuery((current) => {
      if (current === text) setResults(found);
      return current;
    });
  }, []);

  useEffect(() => {
    if (!query.trim()) {
      setResults(null);
      return;
    }
    const timer = setTimeout(() => void search(query).catch((error) => toast.error(String(error))), SEARCH_DELAY_MS);
    return () => clearTimeout(timer);
  }, [query, search]);

  const latestQuery = useRef(query);
  latestQuery.current = query;
  useEffect(() => {
    const unlisten = listen<{ folders: number; done: boolean }>('folder-scan-progress', ({ payload }) => {
      setChecked(payload.done ? null : payload.folders);
      void updateCounts().catch(() => {});
      // The scan may have found more folders for this search.
      if (latestQuery.current.trim()) void search(latestQuery.current).catch(() => {});
    });
    return () => {
      void unlisten.then((stop) => stop());
    };
  }, [search, updateCounts]);

  useLayoutEffect(() => {
    if (path && content && list.current) list.current.scrollTop = scrollPositions.current.get(path) ?? 0;
    // Only when a folder's list first appears, not when its counts are updated.
  }, [path, content === null]);

  useLayoutEffect(() => {
    if (crumbs.current) crumbs.current.scrollLeft = crumbs.current.scrollWidth;
  }, [path]);

  const volume = volumes.find((candidate) => path !== null && isInside(path, candidate.path));
  const isAtTop = !volume || path === volume.path;
  const name = isAtTop ? (volume?.label ?? '') : (path ?? '').slice(parentOf(path ?? '').length + 1);

  const goBack = () => {
    if (query) setQuery('');
    else if (isAtTop || !path) onAnswer(null);
    else show(parentOf(path));
  };
  useModalGate(true, goBack);

  const choose = () => {
    if (!path) return;
    localStorage.setItem(LAST_PLACE_KEY, isAtTop ? path : parentOf(path));
    onAnswer(path);
  };

  const rescan = async () => {
    if (!path) return;
    setIsRescanning(true);
    try {
      const count = await invoke<number>(Invokes.RescanFolders, { path });
      toast.success(t('folderPicker.rescanned', { count }));
      if (currentPath.current === path) await load(path);
    } catch (error) {
      toast.error(String(error));
    } finally {
      setIsRescanning(false);
      setChecked(null);
    }
  };

  const toggleHome = async (folder: string, isHome: boolean) => {
    setPlaces((current) => ({
      ...current,
      homes: isHome ? [...current.homes, folder] : current.homes.filter((home) => home !== folder),
    }));
    try {
      await invoke(Invokes.SetHomeFolder, { path: folder, isHome });
      await startScan();
      if (currentPath.current === parentOf(folder)) await load(parentOf(folder));
    } catch (error) {
      toast.error(String(error));
    }
  };

  const createFolder = async (folderName: string) => {
    const created = `${path}/${folderName}`;
    try {
      await invoke(Invokes.CreateFolder, { path: created });
      show(created);
    } catch (error) {
      toast.error(String(error));
    }
  };

  const toggleSort = () => {
    localStorage.setItem(DESCENDING_KEY, isDescending ? '0' : '1');
    setIsDescending(!isDescending);
  };

  const folders = useMemo(() => {
    if (results) return results;
    return sortByName(content?.folders ?? [], isDescending);
  }, [content, results, isDescending]);

  const describe = (photos: number | null, folderCount: number) =>
    [
      photos === null ? null : t('folderPicker.photos', { count: photos }),
      folderCount > 0 ? t('folderPicker.folders', { count: folderCount }) : null,
    ]
      .filter(Boolean)
      .join(' · ');

  const place = (folder: string) => {
    const on = volumes.find((candidate) => isInside(folder, candidate.path));
    return on ? [on.label, ...parentOf(folder).slice(on.path.length).split('/').filter(Boolean)].join(' › ') : folder;
  };

  const steps = volume && path ? path.slice(volume.path.length).split('/').filter(Boolean) : [];
  const isSearching = query.trim() !== '';
  const sortLabel = isDescending ? t('folderPicker.sortAscending') : t('folderPicker.sortDescending');

  return (
    <div
      aria-label={t('folderPicker.title')}
      aria-modal="true"
      className="fixed inset-0 z-50 flex flex-col bg-bg-primary text-text-primary"
      role="dialog"
    >
      <div className="shrink-0 flex items-center gap-1 px-1 pt-1">
        <button aria-label={t('folderPicker.back')} className={ICON_BUTTON} onClick={goBack}>
          <ArrowLeft size={22} />
        </button>
        <div className="relative flex-1 min-w-0">
          <Search size={18} className="absolute left-3 top-1/2 -translate-y-1/2 text-text-secondary" />
          <input
            aria-label={t('folderPicker.search')}
            className="w-full h-11 pl-10 pr-10 rounded-md bg-surface text-text-primary placeholder:text-text-secondary focus:outline-hidden focus:ring-2 focus:ring-accent"
            onChange={(event) => setQuery(event.target.value)}
            placeholder={t('folderPicker.search')}
            type="text"
            value={query}
          />
          {query && (
            <button
              aria-label={t('folderPicker.clearSearch')}
              className="absolute right-0 top-0 w-11 h-11 flex items-center justify-center text-text-secondary"
              onClick={() => setQuery('')}
            >
              <X size={18} />
            </button>
          )}
        </div>
        <button
          aria-label={t('folderPicker.newFolder')}
          className={ICON_BUTTON}
          disabled={!path || isSearching}
          onClick={() => setIsNaming(true)}
        >
          <FolderPlus size={20} />
        </button>
        <button aria-label={sortLabel} className={ICON_BUTTON} disabled={isSearching} onClick={toggleSort}>
          {isDescending ? <ArrowDownZA size={20} /> : <ArrowDownAZ size={20} />}
        </button>
        <button
          aria-label={t('folderPicker.rescan')}
          className={ICON_BUTTON}
          disabled={!path || isSearching || isRescanning}
          onClick={() => void rescan()}
        >
          <RefreshCw size={20} className={clsx(isRescanning && 'animate-spin')} />
        </button>
      </div>

      {volumes.length > 1 && !isSearching && (
        <div className="shrink-0 flex gap-2 px-3 pt-2 overflow-x-auto">
          {volumes.map((candidate) => (
            <button
              aria-pressed={candidate === volume}
              className={clsx(
                'shrink-0 flex items-center gap-2 h-10 px-3 rounded-md text-sm',
                candidate === volume ? 'bg-accent text-button-text' : 'bg-surface text-text-primary',
              )}
              key={candidate.path}
              onClick={() => show(candidate.path)}
            >
              {candidate.isPrimary ? <Smartphone size={16} /> : <HardDrive size={16} />}
              {candidate.label}
            </button>
          ))}
        </div>
      )}

      {!isSearching && volume && (
        <div className="shrink-0 flex items-center px-2 overflow-x-auto whitespace-nowrap text-sm" ref={crumbs}>
          {[volume.label, ...steps].map((step, index) => (
            <span className="flex items-center" key={index}>
              {index > 0 && <ChevronRight size={14} className="text-text-secondary" />}
              <button
                className={clsx('h-11 px-1.5', index === steps.length ? 'font-semibold' : 'text-text-secondary')}
                onClick={() => show([volume.path, ...steps.slice(0, index)].join('/'))}
              >
                {step}
              </button>
            </span>
          ))}
        </div>
      )}

      <div className="flex-1 min-h-0 overflow-y-auto custom-scrollbar px-2 pt-1" ref={list}>
        {isAtTop && !isSearching && content && (
          <Text className="px-2 pb-1" variant={TextVariants.small}>
            {t('folderPicker.homes')}
          </Text>
        )}
        {folders.map((folder) => (
          <div className="flex items-center" key={folder.path}>
            {isAtTop && !isSearching && (
              <button
                aria-checked={homes.includes(folder.path)}
                aria-label={t('folderPicker.index', { name: folder.name })}
                className="shrink-0 flex items-center justify-center w-11 h-14 rounded-md active:bg-surface"
                onClick={() => void toggleHome(folder.path, !homes.includes(folder.path))}
                role="checkbox"
              >
                {homes.includes(folder.path) ? (
                  <SquareCheck size={20} className="text-accent" />
                ) : (
                  <Square size={20} className="text-text-secondary" />
                )}
              </button>
            )}
            <button
              className="flex-1 min-w-0 min-h-14 flex items-center gap-3 px-2 py-1.5 rounded-md text-left active:bg-surface"
              onClick={() => show(folder.path)}
            >
              <Folder size={22} className="shrink-0 text-text-secondary" />
              <span className="flex-1 min-w-0">
                <Text className="truncate">{folder.name}</Text>
                {results && (
                  <Text variant={TextVariants.small} className="truncate">
                    {place(folder.path)}
                  </Text>
                )}
                <Text variant={TextVariants.small}>{describe(folder.photos, folder.folders)}</Text>
              </span>
              <ChevronRight size={18} className="shrink-0 text-text-secondary" />
            </button>
          </div>
        ))}
        {folders.length === 0 && (isSearching ? results : content) && (
          <Text className="p-3" color={TextColors.secondary}>
            {!isSearching
              ? t('folderPicker.empty')
              : checked === null
                ? t('folderPicker.noResults')
                : t('folderPicker.noResultsYet')}
          </Text>
        )}
      </div>

      {checked !== null && (
        <div className="shrink-0 flex items-center gap-2 px-4 pt-2 text-xs text-text-secondary tabular-nums">
          <LoaderCircle size={14} className="animate-spin" />
          {t('folderPicker.scanning', { count: checked })}
        </div>
      )}
      {!isSearching && (
        <div className="shrink-0 flex items-center gap-3 p-3">
          <Text className="flex-1 min-w-0 truncate" variant={TextVariants.small}>
            {content && describe(content.photos, content.folders.length)}
          </Text>
          <Button className="bg-surface text-text-primary" onClick={() => onAnswer(null)}>
            {t('folderPicker.cancel')}
          </Button>
          <Button className="min-w-0 max-w-[55%]" disabled={!content} onClick={choose}>
            <span className="truncate">{t('folderPicker.select', { name })}</span>
          </Button>
        </div>
      )}
      <CreateFolderModal
        isOpen={isNaming}
        onClose={() => setIsNaming(false)}
        onSave={(value) => void createFolder(value)}
      />
    </div>
  );
}

/** The app's own folder browser for Android, opened with `pickAndroidFolder`. */
export default function FolderPickerModal() {
  const request = useFolderPicker((state) => state.request);
  if (!request) return null;
  return createPortal(<FolderPicker initialPath={request.initialPath} onAnswer={request.answer} />, modalRoot());
}
