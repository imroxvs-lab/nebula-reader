// Paginación de los EPUB que se recuerda entre sesiones, para no volver a
// maquetar el libro entero cada vez que se abre.
import type { TocPosition } from "./toc.ts";

/** Paginación completa de un libro para un tamaño y un estilo. */
export type Pagination = {
  /** Páginas de cada documento del orden de lectura. */
  chapters: number[];
  /** Dónde empieza cada entrada del índice; `null` si no lleva a ningún documento. */
  toc: (TocPosition | null)[];
};

/** El almacenamiento que hace falta de `localStorage` (sustituible en los tests). */
export type PaginationStorage = Pick<Storage, "getItem" | "setItem" | "removeItem">;

const STORAGE_KEY = "nebula.pagination";
/** Paginaciones guardadas: unos diez libros, con el índice abierto y cerrado. */
const MAX_ENTRIES = 20;

type Entry = [key: string, pagination: Pagination];

/** Entradas guardadas, de la más antigua a la más reciente. */
function readEntries(storage: PaginationStorage): Entry[] {
  try {
    const entries: unknown = JSON.parse(storage.getItem(STORAGE_KEY) ?? "[]");
    return Array.isArray(entries) ? entries : [];
  } catch {
    return [];
  }
}

/**
 * Paginación guardada con `key`. Se descarta si no cuadra con el libro abierto
 * (`chapters` documentos y `toc` entradas de índice).
 */
export function loadPagination(
  storage: PaginationStorage,
  key: string,
  chapters: number,
  toc: number,
): Pagination | null {
  const found = readEntries(storage).find((entry) => entry?.[0] === key)?.[1];
  return found?.chapters?.length === chapters && found.toc?.length === toc ? found : null;
}

/** Guarda una paginación como la más reciente y olvida las más antiguas. */
export function savePagination(storage: PaginationStorage, key: string, pagination: Pagination): void {
  const others = readEntries(storage).filter((entry) => entry?.[0] !== key);
  const entries = [...others, [key, pagination]].slice(-MAX_ENTRIES);
  try {
    storage.setItem(STORAGE_KEY, JSON.stringify(entries));
  } catch {
    // Sin espacio: es solo una caché, se empieza de nuevo.
    storage.removeItem(STORAGE_KEY);
  }
}
