/**
 * Decides whether Ctrl+Z belongs to the text being typed or to the project.
 *
 * The browser's own undo must only ever see text that is not stored yet. Its
 * history spans all fields, so it would otherwise put old text back into a
 * field without the project noticing.
 */
const TEXT = 'input:is([type="text"], [type="number"])';

/** The field being typed into and what it held before; null while nothing was typed. */
let draft: { field: HTMLInputElement; original: string } | null = null;

const read = (input: HTMLInputElement) => (input.validity.badInput ? '\0' : input.value);

const textField = (target: EventTarget | null) =>
  target instanceof HTMLInputElement && target.matches(TEXT) ? target : null;

/** Listen before typing changes a field. */
export function typingStarts(event: Event): void {
  const field = textField(event.target);
  if (field && draft?.field !== field) draft = { field, original: read(field) };
}

/** Call once the typed text is stored or given up. */
export function typingEnds(): void {
  draft = null;
}

/** Listen for focus. Coming back from another window does not end the typing. */
export function focusMoves(event: Event): void {
  if (event.target !== draft?.field) draft = null;
}

/** Whether the browser should handle undo or redo in `target` itself. */
export function undoesTyping(target: EventTarget | null, redo: boolean): boolean {
  if (!draft || draft.field !== target) return false;
  // Undoing back to the stored value leaves something to redo, not to undo.
  return redo || read(draft.field) !== draft.original;
}
