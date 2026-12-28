import { Cpu, Gpu, Grip, Microchip } from 'lucide-react';
import { useTranslation } from 'react-i18next';

export type DenoiseDevice = 'npu' | 'gpu' | 'cpu';

const DEVICE_ICONS = { npu: Microchip, gpu: Gpu, cpu: Cpu };

interface DeviceIconProps {
  className?: string;
  device: DenoiseDevice;
  size?: number;
}

export function DeviceIcon({ className, device, size = 18 }: DeviceIconProps) {
  const Icon = DEVICE_ICONS[device];
  return (
    <span className="flex items-center gap-0.5" data-tooltip={device.toUpperCase()}>
      <Icon size={size} className={className} aria-hidden="true" />
      <span className="text-[10px] font-semibold leading-none uppercase">{device}</span>
    </span>
  );
}

interface DenoiseIconProps {
  device: DenoiseDevice | null;
  isOn: boolean;
}

/** Whether a photo was denoised (the same icon as in the menus), and on what. */
export default function DenoiseIcon({ device, isOn }: DenoiseIconProps) {
  const { t } = useTranslation();
  const label = isOn ? t('exportHistory.denoised') : t('exportHistory.notDenoised');
  return (
    <div className="flex items-center gap-2 shrink-0 text-text-secondary">
      {isOn && device && <DeviceIcon device={device} />}
      <span className="relative" role="img" aria-label={label} data-tooltip={label}>
        <Grip size={18} className={isOn ? 'text-accent' : 'opacity-40'} />
        {!isOn && <span className="absolute left-1/2 -top-0.5 h-5.5 w-px bg-current rotate-45" />}
      </span>
    </div>
  );
}
