import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useTranslation } from 'react-i18next';
import { useSettingsStore } from '../../store/useSettingsStore';
import { Invokes } from '../../types/invokes';
import Button from '../ui/Button';
import Text from '../ui/Text';
import LibraryModalFrame from './LibraryModalFrame';

interface DownloadRequest {
  chip: string;
  megabytes: number;
}

/** Asks before AI denoise downloads Qualcomm's NPU libraries, which come with their own license. */
export default function NpuDownloadModal() {
  const { t } = useTranslation();
  const [request, setRequest] = useState<DownloadRequest | null>(null);
  const [isOpen, setIsOpen] = useState(false);
  const [license, setLicense] = useState('');

  useEffect(() => {
    const unlisten = listen<DownloadRequest>('npu-download-request', (event) => {
      setRequest(event.payload);
      setIsOpen(true);
      void import('../../assets/qualcomm-ai-stack-license.txt?raw').then((text) => setLicense(text.default));
    });
    return () => {
      void unlisten.then((stop) => stop());
    };
  }, []);

  const answer = (accepted: boolean, remember: boolean) => {
    setIsOpen(false);
    void invoke(Invokes.AnswerNpuDownload, { accepted });
    const { appSettings, handleSettingsChange } = useSettingsStore.getState();
    if (remember && appSettings) void handleSettingsChange({ ...appSettings, npuDenoise: accepted });
  };

  return (
    <LibraryModalFrame
      footer={
        <>
          <Button
            className="bg-bg-primary shadow-none hover:bg-bg-primary text-white"
            onClick={() => answer(false, true)}
            variant="ghost"
          >
            {t('modals.npuDownload.decline')}
          </Button>
          <Button disabled={!license} onClick={() => answer(true, true)}>
            {t('modals.npuDownload.accept')}
          </Button>
        </>
      }
      isOpen={isOpen}
      // Closed without an answer: the GPU does it until the app is started again.
      onClose={() => answer(false, false)}
      title={t('modals.npuDownload.title')}
    >
      <Text className="mb-3">{t('modals.npuDownload.message', { ...request })}</Text>
      <Text className="mb-3">{t('modals.npuDownload.gpu')}</Text>
      <Text className="mb-2">{t('modals.npuDownload.license')}</Text>
      <div className="h-48 overflow-y-auto custom-scrollbar rounded-md bg-bg-primary p-3 text-xs whitespace-pre-wrap text-text-secondary select-text">
        {license}
      </div>
    </LibraryModalFrame>
  );
}
