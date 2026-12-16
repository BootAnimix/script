/** Recently opened projects, newest first. */
export interface Recent {
  path: string;
  name: string;
}

const KEY = 'bootanimix.recents';
const LIMIT = 6;

function load(): Recent[] {
  try {
    const stored: unknown = JSON.parse(localStorage.getItem(KEY) ?? '[]');
    if (!Array.isArray(stored)) return [];
    return stored.filter((r) => typeof r?.path === 'string' && typeof r?.name === 'string');
  } catch {
    return [];
  }
}

class Recents {
  items = $state<Recent[]>(load());

  add(path: string, name: string): void {
    this.#save([{ path, name }, ...this.items.filter((r) => r.path !== path)].slice(0, LIMIT));
  }

  remove(path: string): void {
    this.#save(this.items.filter((r) => r.path !== path));
  }

  #save(items: Recent[]): void {
    this.items = items;
    localStorage.setItem(KEY, JSON.stringify(items));
  }
}

export const recents = new Recents();
