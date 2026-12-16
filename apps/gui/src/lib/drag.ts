interface DragHandlers {
  onmove: (event: PointerEvent) => void;
  /** `dropped` is false for a plain click and when Escape cancelled the drag. */
  onend: (dropped: boolean) => void;
  /** Pixels to travel before it counts as a drag. */
  threshold?: number;
}

/**
 * Follow the pointer until it is released. HTML drag and drop is unavailable
 * inside the app window, because the system uses it for dropped files.
 */
export function trackDrag(
  start: PointerEvent,
  { onmove, onend, threshold = 5 }: DragHandlers,
): void {
  if (start.button !== 0) return;
  let dragging = threshold === 0;

  const move = (event: PointerEvent) => {
    const distance = Math.hypot(event.clientX - start.clientX, event.clientY - start.clientY);
    dragging ||= distance >= threshold;
    if (dragging) onmove(event);
  };
  const finish = (dropped: boolean) => {
    window.removeEventListener('pointermove', move);
    window.removeEventListener('pointerup', release);
    window.removeEventListener('pointercancel', cancel);
    window.removeEventListener('keydown', escape, true);
    onend(dropped);
  };
  const release = () => finish(dragging);
  const cancel = () => finish(false);
  const escape = (event: KeyboardEvent) => {
    if (event.key !== 'Escape') return;
    event.stopPropagation();
    cancel();
  };

  window.addEventListener('pointermove', move);
  window.addEventListener('pointerup', release);
  window.addEventListener('pointercancel', cancel);
  window.addEventListener('keydown', escape, true);
}
