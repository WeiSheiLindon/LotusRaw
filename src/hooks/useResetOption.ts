import type { MouseEvent } from 'react';
import { RotateCcw } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { useContextMenu } from '../context/ContextMenuContext';

interface ResetTarget {
  isDefault?: boolean;
  name?: string;
  reset(): void;
}

/** Adds options that reset just the control that was right-clicked or held to the context menu around it. */
export const useResetOption = () => {
  const { t } = useTranslation();
  const { addControlOptions } = useContextMenu();

  return (event: MouseEvent, targets: Array<ResetTarget>) =>
    addControlOptions?.(
      event,
      targets.map(({ isDefault, name, reset }) => ({
        label: name ? t('ui.slider.resetNamed', { name }) : t('ui.slider.reset'),
        icon: RotateCcw,
        disabled: isDefault,
        onClick: reset,
      })),
    );
};
