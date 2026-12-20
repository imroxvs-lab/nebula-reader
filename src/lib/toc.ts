export type TocPosition = { spine: number; page: number };

/**
 * Busca la última entrada del índice cuyo destino no supera la posición de lectura.
 * En PDF se usa el documento 0. En EPUB, cada documento tiene su propia paginación.
 */
export function tocLookup(positions: readonly (TocPosition | null)[]) {
  const starts: (TocPosition & { index: number })[] = [];
  positions.forEach((position, index) => {
    if (!position) return;
    const { spine, page } = position;
    // Si una entrada posterior apunta al mismo lugar o antes, siempre gana
    // sobre la anterior. Así también se admiten índices fuera de orden.
    while (starts.length > 0) {
      const last = starts[starts.length - 1];
      if (last.spine < spine || (last.spine === spine && last.page < page)) break;
      starts.pop();
    }
    starts.push({ spine, page, index });
  });

  return (spine: number, page: number): number => {
    let low = 0;
    let high = starts.length;
    while (low < high) {
      const mid = Math.floor((low + high) / 2);
      const entry = starts[mid];
      if (entry.spine < spine || (entry.spine === spine && entry.page <= page)) low = mid + 1;
      else high = mid;
    }
    return starts[low - 1]?.index ?? -1;
  };
}
