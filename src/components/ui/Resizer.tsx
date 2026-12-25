import clsx from 'clsx';
import type { MouseEventHandler, PointerEventHandler } from 'react';
import { Orientation } from '../../types/ui';
import { EXACT_TOUCH_AREA } from '../../utils/touch';

interface ResizerProps {
  direction: Orientation;
  onMouseDown: PointerEventHandler<HTMLDivElement>;
  onDoubleClick?: MouseEventHandler<HTMLDivElement>;
}

const Resizer = ({ direction, onMouseDown, onDoubleClick }: ResizerProps) => (
  <div
    className={clsx('shrink-0 bg-transparent z-10 touch-none', {
      'w-2 cursor-col-resize': direction === Orientation.Vertical,
      'h-2 cursor-row-resize phone:relative phone:before:absolute phone:before:inset-x-0 phone:before:top-0 phone:before:-bottom-2 phone:flex phone:items-center phone:justify-center phone:after:h-1 phone:after:w-8 phone:after:rounded-full phone:after:bg-text-secondary/50':
        direction === Orientation.Horizontal,
    })}
    role="separator"
    {...EXACT_TOUCH_AREA}
    aria-orientation={direction === Orientation.Vertical ? 'vertical' : 'horizontal'}
    onPointerDown={onMouseDown}
    onDoubleClick={onDoubleClick}
    style={{ touchAction: 'none' }}
  />
);

export default Resizer;
