// Ejecutar con node --test scripts/toc.test.mjs
import assert from "node:assert/strict";
import test from "node:test";
import { tocLookup } from "../src/lib/toc.ts";

test("sin destinos válidos no hay sección activa", () => {
  assert.equal(tocLookup([])(0, 0), -1);
  assert.equal(tocLookup([null, null])(0, 1), -1);
});

test("el último destino aplicable prevalece incluso con saltos hacia atrás y empates", () => {
  const positions = [
    { spine: 0, page: 2 },
    { spine: 0, page: 8 },
    null,
    { spine: 0, page: 5 },
    { spine: 0, page: 5 },
    { spine: 2, page: 0 },
    { spine: 1, page: 3 },
    { spine: 3, page: 1 },
  ];
  const lookup = tocLookup(positions);
  for (let spine = 0; spine < 5; spine++) {
    for (let page = 0; page < 10; page++) {
      const expected = positions.findLastIndex(
        (at) => at && (at.spine < spine || (at.spine === spine && at.page <= page)),
      );
      assert.equal(lookup(spine, page), expected);
    }
  }
});
