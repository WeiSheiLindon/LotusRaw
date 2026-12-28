import { invoke } from '@tauri-apps/api/core';
import { Loader2, TriangleAlert } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { useEditorStore } from '../../../store/useEditorStore';
import { Invokes } from '../../../types/invokes';
import { DeviceIcon } from '../../ui/DenoiseIcon';

const retry = async () => {
  await invoke(Invokes.RetryAiDenoise);
  // Rendering the photo again starts its denoise.
  useEditorStore.getState().setEditor((state) => ({ aiDenoiseErrors: {}, adjustments: { ...state.adjustments } }));
};

/** Shows what AI denoise is running on, or that it failed. Tapping the failure tries again. */
export default function DenoiseStatus() {
  const { t } = useTranslation();
  const path = useEditorStore((state) => state.selectedImage?.path ?? '');
  const isEnabled = useEditorStore((state) => !!state.adjustments.aiDenoiseEnabled);
  const progress = useEditorStore((state) => state.aiDenoiseProgress[path]);
  const device = useEditorStore((state) => state.aiDenoiseDevices[path]);
  const error = useEditorStore((state) => state.aiDenoiseErrors[path]);

  if (progress !== undefined) {
    return (
      <div className="flex items-center gap-1 text-accent" role="status" aria-label={t('editor.ai.denoising')}>
        {device ? (
          <DeviceIcon device={device} size={16} className="animate-pulse" />
        ) : (
          <Loader2 size={16} className="animate-spin" />
        )}
        <span className="text-[10px] leading-none tabular-nums">{Math.round(progress * 100)}%</span>
      </div>
    );
  }
  if (!error || !isEnabled) return null;
  return (
    <button
      className="p-1.5 text-red-400"
      onClick={() => void retry().catch(console.error)}
      aria-label={t('editor.ai.denoiseRetry')}
      data-tooltip={t('editor.ai.denoiseRetry')}
    >
      <TriangleAlert size={18} />
    </button>
  );
}
