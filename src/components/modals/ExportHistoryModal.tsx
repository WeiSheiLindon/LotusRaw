import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { TriangleAlert } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { toast } from 'react-toastify';
import { TextColors, TextVariants } from '../../types/typography';
import { Invokes } from '../../types/invokes';
import Button from '../ui/Button';
import DenoiseIcon, { type DenoiseDevice } from '../ui/DenoiseIcon';
import Text from '../ui/Text';
import LibraryModalFrame from './LibraryModalFrame';

export interface ExportHistoryEntry {
  /** Milliseconds since 1970. */
  time: number;
  path: string;
  fileName: string;
  seconds: number;
  denoised: boolean;
  denoiseDevice: DenoiseDevice | null;
  denoiseSeconds: number | null;
  error: string | null;
}

interface ExportHistoryModalProps {
  isOpen: boolean;
  onClose(): void;
}

const formatDuration = (seconds: number) => {
  if (seconds < 59.95) return `${seconds.toFixed(1)} s`;
  const whole = Math.round(seconds);
  return `${Math.floor(whole / 60)} min ${whole % 60} s`;
};

/** The exports of this device: whether each was denoised, on what, and how long it took. */
export default function ExportHistoryModal({ isOpen, onClose }: ExportHistoryModalProps) {
  const { t, i18n } = useTranslation();
  const [entries, setEntries] = useState<ExportHistoryEntry[] | null>(null);

  useEffect(() => {
    if (!isOpen) return;
    const load = () =>
      invoke<ExportHistoryEntry[]>(Invokes.GetExportHistory)
        .then(setEntries)
        .catch((err) => toast.error(String(err)));
    void load();
    const unlisten = listen('export-history-changed', load);
    return () => {
      void unlisten.then((stop) => stop());
    };
  }, [isOpen]);

  const clear = () => {
    invoke(Invokes.ClearExportHistory)
      .then(() => setEntries([]))
      .catch((err) => toast.error(String(err)));
  };

  const dateFormat = new Intl.DateTimeFormat(i18n.language, { dateStyle: 'medium', timeStyle: 'short' });

  return (
    <LibraryModalFrame
      isOpen={isOpen}
      onClose={onClose}
      title={t('exportHistory.title')}
      footer={
        <>
          <Button variant="ghost" onClick={clear} disabled={!entries?.length}>
            {t('exportHistory.clear')}
          </Button>
          <Button onClick={onClose}>{t('exportHistory.close')}</Button>
        </>
      }
    >
      {entries?.length === 0 && <Text color={TextColors.secondary}>{t('exportHistory.empty')}</Text>}
      <ul className="divide-y divide-border-color/20">
        {entries?.map((entry) => (
          <li key={`${entry.time}-${entry.fileName}`} className="flex items-center gap-3 py-2">
            <div className="flex-1 min-w-0">
              <Text className="truncate">{entry.fileName}</Text>
              <Text variant={TextVariants.small} className="truncate">
                {dateFormat.format(entry.time)}
              </Text>
              {entry.error && (
                <Text variant={TextVariants.small} color={TextColors.error} className="wrap-break-word">
                  {entry.error}
                </Text>
              )}
            </div>
            {entry.error ? (
              <TriangleAlert size={18} className="shrink-0 text-red-400" aria-label={t('exportHistory.failed')} />
            ) : (
              <>
                <DenoiseIcon isOn={entry.denoised} device={entry.denoiseDevice} />
                <div className="w-20 shrink-0 text-right tabular-nums">
                  <Text>{formatDuration(entry.seconds)}</Text>
                  {entry.denoiseSeconds !== null && (
                    <Text variant={TextVariants.small}>
                      {t('exportHistory.denoiseTime', { time: formatDuration(entry.denoiseSeconds) })}
                    </Text>
                  )}
                </div>
              </>
            )}
          </li>
        ))}
      </ul>
    </LibraryModalFrame>
  );
}
