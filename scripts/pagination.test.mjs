// Ejecutar con node --test scripts/pagination.test.mjs
import assert from "node:assert/strict";
import test from "node:test";
import { loadPagination, savePagination } from "../src/lib/pagination.ts";

function memoryStorage(limit = Infinity) {
  const items = new Map();
  return {
    getItem: (key) => items.get(key) ?? null,
    setItem: (key, value) => {
      if (value.length > limit) throw new Error("QuotaExceededError");
      items.set(key, value);
    },
    removeItem: (key) => items.delete(key),
    items,
  };
}

const sample = (pages) => ({ chapters: [pages, 3], toc: [{ spine: 1, page: 0 }, null] });

test("se recupera la paginación guardada con la misma clave", () => {
  const storage = memoryStorage();
  savePagination(storage, "a", sample(5));
  savePagination(storage, "a", sample(7));
  assert.deepEqual(loadPagination(storage, "a", 2, 2), sample(7));
  assert.equal(loadPagination(storage, "b", 2, 2), null);
});

test("se descarta si no cuadra con el libro", () => {
  const storage = memoryStorage();
  savePagination(storage, "a", sample(5));
  assert.equal(loadPagination(storage, "a", 3, 2), null);
  assert.equal(loadPagination(storage, "a", 2, 1), null);
});

test("solo se conservan las más recientes", () => {
  const storage = memoryStorage();
  for (let i = 0; i < 30; i++) savePagination(storage, String(i), sample(i));
  assert.equal(loadPagination(storage, "9", 2, 2), null);
  assert.deepEqual(loadPagination(storage, "10", 2, 2), sample(10));
});

test("el contenido dañado o la falta de espacio no provocan errores", () => {
  const damaged = memoryStorage();
  for (const value of ["{", "null", "[null]", '[["a"]]', '[["a",{"chapters":3}]]']) {
    damaged.items.set("nebula.pagination", value);
    assert.equal(loadPagination(damaged, "a", 2, 2), null);
  }
  savePagination(damaged, "a", sample(1));
  assert.deepEqual(loadPagination(damaged, "a", 2, 2), sample(1));

  const full = memoryStorage(10);
  savePagination(full, "a", sample(1));
  assert.equal(full.items.size, 0);
});
