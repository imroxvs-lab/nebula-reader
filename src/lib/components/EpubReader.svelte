<script lang="ts">
  import { untrack } from "svelte";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { api, epubBase, epubUrl, errorMessage } from "#lib/api.ts";
  import { FONT_SIZE, LINE_HEIGHT, MARGINS, epubStyle } from "#lib/stores/epubStyle.svelte.ts";
  import { BookmarkList } from "#lib/stores/bookmarks.svelte.ts";
  import { library } from "#lib/stores/library.svelte.ts";
  import { nav } from "#lib/stores/nav.svelte.ts";
  import { toasts } from "#lib/stores/toasts.svelte.ts";
  import { tocLookup, type TocPosition } from "#lib/toc.ts";
  import type { Book, Bookmark, EpubStyle, EpubTheme, SpineItem, TocEntry } from "#lib/types.ts";
  import BookmarksPanel from "./BookmarksPanel.svelte";
  import TocPanel, { type TocItem } from "./TocPanel.svelte";

  let { book }: { book: Book } = $props();

  /** Paginación completa del libro para el tamaño y estilo actuales. */
  type Pagination = { chapters: number[]; toc: (TocPosition | null)[] };

  const SAVE_DEBOUNCE_MS = 600;
  /** Espera tras un cambio de tamaño o estilo antes de repaginar el libro entero. */
  const MEASURE_DELAY_MS = 400;
  /** Tope de espera por las imágenes de un capítulo al medirlo. */
  const MEASURE_IMAGES_MS = 1500;
  /** Paginaciones completas que se recuerdan (distintos tamaños o estilos). */
  const MEASURE_CACHE_SIZE = 4;
  const CHROME_HIDE_MS = 3000;
  const WHEEL_LOCK_MS = 250;
  const STYLE_ID = "nebula-reader-style";
  /** A partir de este ancho de página se muestran dos columnas (como un libro abierto). */
  const TWO_COLUMNS_FROM = 1000;
  /** Elementos que nunca deben llegar al documento mostrado. */
  const BLOCKED = "script, iframe, frame, object, embed, applet, form, meta[http-equiv], base";

  const themes: { value: EpubTheme; label: string }[] = [
    { value: "paper", label: "Papel" },
    { value: "sepia", label: "Sepia" },
    { value: "dark", label: "Oscuro" },
  ];
  const THEME_COLORS: Record<EpubTheme, { bg: string; fg: string; link: string }> = {
    paper: { bg: "#fbfaf7", fg: "#1f1f1f", link: "#5b3fc4" },
    sepia: { bg: "#f4ecd8", fg: "#4a3b28", link: "#8a4b17" },
    dark: { bg: "#1b1b1f", fg: "#dcdcdc", link: "#b4a3ff" },
  };
  const FONT_STACKS = {
    serif: '"Georgia", "Cambria", "Palatino Linotype", serif',
    sans: '"Segoe UI Variable Text", "Segoe UI", system-ui, sans-serif',
  } as const;

  let spine = $state.raw<SpineItem[]>([]);
  let toc = $state.raw<TocEntry[]>([]);
  let chapter = $state(0);
  let page = $state(0);
  let pages = $state(1);
  let ready = $state(false);
  let loading = $state(true);
  let panel = $state<"toc" | "style" | "bookmarks" | null>(null);
  // El lector se recrea al cambiar de libro (`{#key}`), así que el id es fijo.
  const bookmarks = untrack(() => new BookmarkList(book.id));
  let chromeVisible = $state(true);
  let frame: HTMLIFrameElement | undefined = $state();
  let frameWidth = $state(0);
  let frameHeight = $state(0);
  /** Iframe oculto con el que se pagina el libro entero en segundo plano. */
  let measureFrame: HTMLIFrameElement | undefined = $state();
  let pagination = $state.raw<Pagination | null>(null);
  /** Capítulo al que corresponde `pages` (mientras carga otro, aún es el anterior). */
  let pagedChapter = $state(-1);

  const style = $derived(epubStyle.value);
  const colors = $derived(THEME_COLORS[style.theme]);
  /** Tamaño acumulado antes de cada documento; el último valor es el total. */
  const sizeOffsets = $derived.by(() => {
    const result = [0];
    for (const item of spine) result.push(result[result.length - 1] + Math.max(item.size, 1));
    return result;
  });

  /** Fracción del libro leída al terminar la página actual. */
  const percent = $derived.by(() => {
    const total = sizeOffsets[sizeOffsets.length - 1];
    if (spine.length === 0 || total === 0) return 0;
    const current = sizeOffsets[chapter + 1] - sizeOffsets[chapter];
    return Math.min(1, (sizeOffsets[chapter] + ((page + 1) / pages) * current) / total);
  });

  /** Posición en el spine de cada ruta. */
  const spineIndex = $derived(new Map(spine.map((item, index) => [item.href, index])));
  /** Documento del spine al que apunta cada entrada del índice (−1 si a ninguno). */
  const tocSpine = $derived(toc.map((entry) => spineIndex.get(entry.href) ?? -1));

  /** Primera página (desde 0) de cada documento en el libro; el último valor es el total. */
  const offsets = $derived.by(() => {
    if (!pagination) return null;
    const result = [0];
    for (const count of pagination.chapters) result.push(result[result.length - 1] + count);
    return result;
  });
  // Solo las páginas posteriores al capítulo visible se desplazan si las
  // imágenes tardías cambian su recuento respecto a la medición.
  const pageDelta = $derived(pagination && pagedChapter === chapter ? pages - pagination.chapters[chapter] : 0);
  const totalPages = $derived(offsets ? offsets[offsets.length - 1] + pageDelta : null);
  const globalPage = $derived(offsets && pagedChapter === chapter ? offsets[chapter] + page + 1 : null);

  /**
   * Entrada del índice de la posición actual: la última que empieza en esta
   * página o antes. Sin paginación completa, solo se compara el capítulo.
   */
  const findSection = $derived(
    tocLookup(pagination?.toc ?? tocSpine.map((spine) => spine < 0 ? null : { spine, page: 0 })),
  );
  const currentTocIndex = $derived(findSection(chapter, page));
  const currentToc = $derived<TocEntry | null>(toc[currentTocIndex] ?? null);

  const tocItems = $derived<TocItem[]>(
    toc.map((entry, index) => {
      const at = pagination?.toc[index];
      const shift = pageDelta && at && at.spine > chapter ? pageDelta : 0;
      return {
        title: entry.title,
        level: entry.level,
        page: at && offsets ? offsets[at.spine] + at.page + 1 + shift : null,
        disabled: tocSpine[index] === -1,
      };
    }),
  );

  // ---------- Apertura y progreso ----------

  $effect(() => {
    const id = book.id;
    const lifetime = new AbortController();
    // Sin seguimiento: `load` lee `loaded` y reabriría el libro al cambiar.
    untrack(() => void epubStyle.load());
    api
      .openBook(id)
      .then(async (opened) => {
        if (lifetime.signal.aborted) return;
        if (opened.content.type !== "epub") throw new Error("El libro no es un EPUB.");
        void bookmarks.load();
        spine = opened.content.spine;
        toc = opened.content.toc;
        const locator = opened.progress?.locator;
        const start = locator?.type === "epub" ? locator : { spine: 0, position: 0 };
        await frameReady(() => frame, lifetime.signal);
        if (lifetime.signal.aborted) return;
        const doc = frameDoc();
        if (doc) attachHandlers(doc);
        await loadChapter(Math.min(start.spine, spine.length - 1), { position: start.position });
        if (!lifetime.signal.aborted) ready = true;
      })
      .catch((error) => {
        if (lifetime.signal.aborted) return;
        toasts.show("error", `No se pudo abrir «${book.title}»`, errorMessage(error));
        nav.closeReader();
      });
    return () => {
      lifetime.abort();
      chapterRequest?.abort();
      void api.closeBook(id).catch(() => {});
    };
  });

  let pendingSave: (() => void) | null = null;
  $effect(() => {
    if (!ready) return;
    const id = book.id;
    const locator = { type: "epub" as const, spine: chapter, position: pages > 1 ? page / pages : 0 };
    const fraction = percent;
    const save = () => void api.saveProgress(id, locator, fraction).catch(() => {});
    pendingSave = save;
    const timer = setTimeout(() => {
      save();
      pendingSave = null;
    }, SAVE_DEBOUNCE_MS);
    return () => clearTimeout(timer);
  });

  $effect(() => {
    return () => {
      pendingSave?.();
      library.refresh();
    };
  });

  // ---------- Documento del iframe ----------

  function frameDoc(): Document | null {
    return frame?.contentDocument ?? null;
  }

  /** Espera a que el iframe tenga su documento vacío (srcdoc) cargado. */
  function frameReady(target: () => HTMLIFrameElement | undefined, signal: AbortSignal): Promise<void> {
    return new Promise((resolve) => {
      const check = () => {
        const doc = target()?.contentDocument;
        if (signal.aborted || (doc && doc.readyState === "complete" && doc.body)) resolve();
        else setTimeout(check, 16);
      };
      check();
    });
  }

  async function fetchChapter(href: string, signal: AbortSignal): Promise<Document> {
    const response = await fetch(epubUrl(book, href), { signal });
    if (!response.ok) throw new Error(await response.text());
    const text = await response.text();
    const type = response.headers.get("content-type") ?? "";
    const parser = new DOMParser();
    if (!type.includes("text/html")) {
      const xml = parser.parseFromString(text, "application/xhtml+xml");
      if (!xml.querySelector("parsererror")) return xml;
    }
    // XHTML mal formado (frecuente) o HTML: el analizador HTML es tolerante.
    return parser.parseFromString(text, "text/html");
  }

  /** Elimina todo lo que pueda ejecutar código o salir del libro. */
  function sanitize(doc: Document) {
    doc.querySelectorAll(BLOCKED).forEach((element) => element.remove());
    for (const element of doc.querySelectorAll("*")) {
      // La colección de atributos es viva: recorrerla al revés permite borrar sin copiarla.
      for (let i = element.attributes.length - 1; i >= 0; i--) {
        const attribute = element.attributes[i];
        const name = attribute.name.toLowerCase();
        if (name.startsWith("on")) element.removeAttribute(attribute.name);
        else if (name === "href" || name.endsWith(":href") || name === "src") {
          if (attribute.value.trim().toLowerCase().startsWith("javascript:")) element.removeAttribute(attribute.name);
        }
      }
    }
  }

  function ensureHead(doc: Document): Element {
    const root = doc.documentElement;
    let head = root.querySelector(":scope > head");
    if (!head) {
      head = doc.createElementNS(root.namespaceURI, "head");
      root.insertBefore(head, root.firstChild);
    }
    return head;
  }

  /** Libera el temporizador al terminar o cancelar la espera de recursos. */
  async function waitForResources(work: Promise<unknown>, ms: number, signal: AbortSignal) {
    if (signal.aborted) return;
    const stop = Promise.withResolvers<void>();
    const timer = setTimeout(stop.resolve, ms);
    const cancel = () => stop.resolve();
    signal.addEventListener("abort", cancel, { once: true });
    try {
      await Promise.race([work, stop.promise]);
    } finally {
      clearTimeout(timer);
      signal.removeEventListener("abort", cancel);
    }
  }

  /** Espera a las hojas de estilo y fuentes, con un tope para no bloquear la lectura. */
  async function settle(doc: Document, signal: AbortSignal) {
    const sheets = [...doc.querySelectorAll<HTMLLinkElement>('link[rel~="stylesheet"]')].map(
      (link) =>
        link.sheet
          ? Promise.resolve()
          : new Promise<void>((resolve) => {
              link.addEventListener("load", () => resolve(), { once: true });
              link.addEventListener("error", () => resolve(), { once: true });
            }),
    );
    await waitForResources(Promise.all(sheets).then(() => doc.fonts.ready), 1500, signal);
  }

  /** Sustituye el contenido de `doc` por un documento del libro, saneado y con el estilo del lector. */
  async function renderChapter(doc: Document, item: SpineItem, signal: AbortSignal) {
    const source = await fetchChapter(item.href, signal);
    signal.throwIfAborted();
    sanitize(source);
    const head = ensureHead(source);
    const base = source.createElementNS(source.documentElement.namespaceURI, "base") as HTMLBaseElement;
    const directory = item.href.includes("/") ? item.href.slice(0, item.href.lastIndexOf("/") + 1) : "";
    base.setAttribute("href", epubBase(book) + directory.split("/").map(encodeURIComponent).join("/"));
    head.insertBefore(base, head.firstChild);

    const imported = doc.importNode(source.documentElement, true);
    doc.replaceChild(imported, doc.documentElement);
    applyStyle(doc);
  }

  let chapterRequest: AbortController | undefined;
  async function loadChapter(
    index: number,
    target: { position?: number; fragment?: string | null; last?: boolean } = {},
  ) {
    const doc = frameDoc();
    const item = spine[index];
    if (!doc || !item) return;
    chapterRequest?.abort();
    chapterRequest = new AbortController();
    const { signal } = chapterRequest;
    loading = true;
    try {
      await renderChapter(doc, item, signal);
      if (signal.aborted) return;
      chapter = index;
      await settle(doc, signal);
      if (signal.aborted) return;
      paginate();

      if (target.last) page = pages - 1;
      else if (target.fragment) page = pageOfFragment(target.fragment);
      else page = Math.min(pages - 1, Math.floor((target.position ?? 0) * pages + 1e-6));
      scrollToPage();
    } catch (error) {
      if (!signal.aborted) toasts.show("error", "No se pudo mostrar el capítulo", errorMessage(error));
    } finally {
      if (!signal.aborted) loading = false;
    }
  }

  function styleSheet(current: EpubStyle): string {
    const margin = Math.round(current.margin);
    // n columnas por página: ancho = (W − 2·n·M) / n y hueco 2·M, de modo que el
    // paso entre páginas es exactamente el ancho de la ventana (W).
    const columns = pageWidth() >= TWO_COLUMNS_FROM ? 2 : 1;
    const font =
      current.font === "original"
        ? ""
        : `body, body *:not(code):not(pre):not(kbd):not(samp) { font-family: ${FONT_STACKS[current.font]} !important; }`;
    return `
      html {
        height: 100% !important; margin: 0 !important; padding: 0 !important;
        overflow: hidden !important; font-size: ${current.fontSize}% !important;
        background: ${colors.bg} !important;
      }
      body {
        margin: 0 !important; padding: 0 ${margin}px !important; box-sizing: border-box !important;
        height: 100vh !important; max-width: none !important; min-width: 0 !important;
        column-width: calc((100vw - ${margin * 2 * columns}px) / ${columns}) !important;
        column-gap: ${margin * 2}px !important; column-fill: auto !important;
        background: ${colors.bg} !important; color: ${colors.fg} !important;
        line-height: ${current.lineHeight} !important;
        overflow-wrap: break-word; hyphens: auto; -webkit-font-smoothing: antialiased;
      }
      body p, body li, body div, body blockquote, body dd { line-height: ${current.lineHeight} !important; }
      body *:not(svg):not(svg *) { color: inherit !important; background-color: transparent !important; }
      body a:link, body a:visited, body a:link *, body a:visited * { color: ${colors.link} !important; }
      img, svg, video, picture {
        max-width: 100% !important; max-height: calc(100vh - 2rem) !important;
        height: auto; object-fit: contain; break-inside: avoid;
      }
      pre { white-space: pre-wrap !important; }
      table { max-width: 100%; }
      ::selection { background: rgba(124, 92, 255, 0.35); }
      ${font}
    `;
  }

  function applyStyle(doc: Document) {
    const head = doc.head ?? doc.documentElement;
    let element = doc.getElementById(STYLE_ID);
    if (!element) {
      element = doc.createElement("style");
      element.id = STYLE_ID;
    }
    // Siempre al final, para tener prioridad sobre las hojas del libro.
    if (head.lastElementChild !== element) head.appendChild(element);
    const css = styleSheet(style);
    // Reescribir un <style> dispara su evento `load`: solo si cambia.
    if (element.textContent !== css) element.textContent = css;
  }

  // ---------- Paginación ----------

  function pageWidth(): number {
    return frame?.contentWindow?.innerWidth ?? 1;
  }

  /** Páginas (pantallas) que ocupa el documento cargado en `doc`. */
  function countPages(doc: Document): number {
    const scroller = doc.scrollingElement;
    const width = doc.defaultView?.innerWidth ?? 1;
    return scroller ? Math.max(1, Math.ceil((scroller.scrollWidth - 2) / width)) : 1;
  }

  /** Página (desde 0) de `doc` en la que está el ancla `fragment`; 0 si no existe. */
  function fragmentPage(doc: Document, fragment: string, count: number): number {
    const element = doc.getElementById(fragment) ?? doc.getElementsByName(fragment)[0];
    const scroller = doc.scrollingElement;
    if (!element || !scroller) return 0;
    const left = element.getBoundingClientRect().left + scroller.scrollLeft;
    const width = doc.defaultView?.innerWidth ?? 1;
    return Math.min(count - 1, Math.max(0, Math.floor(left / width)));
  }

  function paginate() {
    const doc = frameDoc();
    if (!doc?.scrollingElement) return;
    pages = countPages(doc);
    page = Math.min(page, pages - 1);
    pagedChapter = chapter;
  }

  function scrollToPage() {
    const scroller = frameDoc()?.scrollingElement;
    if (scroller) scroller.scrollLeft = page * pageWidth();
  }

  function pageOfFragment(fragment: string): number {
    const doc = frameDoc();
    return doc ? fragmentPage(doc, fragment, pages) : 0;
  }

  // ---------- Paginación del libro entero ----------

  /** Espera a las imágenes del documento (cambian su altura), con un tope. */
  async function imagesSettled(doc: Document, signal: AbortSignal) {
    const pending = [...doc.images]
      .filter((image) => !image.complete)
      .map(
        (image) =>
          new Promise<void>((resolve) => {
            image.addEventListener("load", () => resolve(), { once: true });
            image.addEventListener("error", () => resolve(), { once: true });
          }),
      );
    if (pending.length === 0) return;
    await waitForResources(Promise.all(pending), MEASURE_IMAGES_MS, signal);
  }

  /**
   * Pagina todos los documentos en el iframe oculto, que tiene el tamaño y el
   * estilo del visible, y calcula dónde empieza cada entrada del índice.
   */
  async function measureBook(signal: AbortSignal, key: string) {
    await frameReady(() => measureFrame, signal);
    const doc = measureFrame?.contentDocument;
    if (!doc || signal.aborted) return;
    const chapters: number[] = [];
    const positions: (TocPosition | null)[] = toc.map(() => null);
    const entriesBySpine = new Map<number, number[]>();
    tocSpine.forEach((target, entry) => {
      if (target === -1) return;
      const entries = entriesBySpine.get(target);
      if (entries) entries.push(entry);
      else entriesBySpine.set(target, [entry]);
    });
    for (const [index, item] of spine.entries()) {
      let count = 1;
      try {
        await renderChapter(doc, item, signal);
        await settle(doc, signal);
        if (signal.aborted) return;
        await imagesSettled(doc, signal);
        if (signal.aborted) return;
        count = countPages(doc);
      } catch {
        if (signal.aborted) return;
        // Documento ilegible: el lector tampoco podrá mostrarlo; cuenta como una página.
      }
      chapters.push(count);
      for (const entry of entriesBySpine.get(index) ?? []) {
        const fragment = toc[entry].fragment;
        positions[entry] = { spine: index, page: fragment ? fragmentPage(doc, fragment, count) : 0 };
      }
      // Cede el hilo entre capítulos para no entorpecer la lectura.
      await new Promise((resolve) => setTimeout(resolve, 0));
      if (signal.aborted) return;
    }
    // Libera el último capítulo medido (sus imágenes decodificadas siguen en memoria si no).
    doc.body?.replaceChildren();
    pagination = { chapters, toc: positions };
    measured.delete(key);
    measured.set(key, pagination);
    if (measured.size > MEASURE_CACHE_SIZE) measured.delete(measured.keys().next().value ?? "");
  }

  /**
   * Paginaciones recientes por tamaño y estilo. Abrir o cerrar el índice
   * lateral cambia el ancho de la página: así no se recalcula cada vez.
   */
  const measured = new Map<string, Pagination>();

  // Se repagina el libro al abrirlo y cuando cambia algo que mueve el texto
  // (tamaño del lector, fuente, tamaño, interlineado o márgenes; no el tema).
  $effect(() => {
    if (!ready || !measureFrame || frameWidth === 0 || frameHeight === 0) return;
    void spine;
    void toc;
    const key = [frameWidth, frameHeight, style.font, style.fontSize, style.lineHeight, style.margin].join("|");
    const cached = measured.get(key);
    untrack(() => (pagination = cached ?? null));
    if (cached) return;
    const controller = new AbortController();
    const target = measureFrame;
    const timer = setTimeout(() => void measureBook(controller.signal, key), MEASURE_DELAY_MS);
    return () => {
      clearTimeout(timer);
      controller.abort();
      target.contentDocument?.body?.replaceChildren();
    };
  });

  /** Recalcula páginas conservando la posición relativa (cambio de tamaño o de estilo). */
  function relayout() {
    const doc = frameDoc();
    if (!doc || !ready) return;
    const position = pages > 1 ? page / pages : 0;
    applyStyle(doc);
    requestAnimationFrame(() => {
      paginate();
      page = Math.min(pages - 1, Math.floor(position * pages + 1e-6));
      scrollToPage();
    });
  }

  /** Agrupa varias repaginaciones seguidas (p. ej. muchas imágenes) en una. */
  let relayoutTimer: ReturnType<typeof setTimeout> | undefined;
  function scheduleRelayout() {
    clearTimeout(relayoutTimer);
    relayoutTimer = setTimeout(relayout, 80);
  }

  // Solo depende del estilo: `relayout` lee y escribe `page`/`pages`, y sin
  // `untrack` el efecto se volvería a disparar indefinidamente.
  $effect(() => {
    void style.theme;
    void style.font;
    void style.fontSize;
    void style.lineHeight;
    void style.margin;
    untrack(relayout);
  });

  $effect(() => {
    if (!frame) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const observer = new ResizeObserver(() => {
      clearTimeout(timer);
      timer = setTimeout(relayout, 120);
    });
    observer.observe(frame);
    return () => {
      observer.disconnect();
      clearTimeout(timer);
      clearTimeout(relayoutTimer);
    };
  });

  // ---------- Navegación ----------

  async function next() {
    if (loading) return;
    if (page < pages - 1) {
      page += 1;
      scrollToPage();
    } else if (chapter < spine.length - 1) {
      await loadChapter(chapter + 1);
    }
  }

  async function previous() {
    if (loading) return;
    if (page > 0) {
      page -= 1;
      scrollToPage();
    } else if (chapter > 0) {
      await loadChapter(chapter - 1, { last: true });
    }
  }

  /** Inicio de un capítulo: documento del spine, página dentro de él y ancla. */
  type ChapterStart = { spine: number; page: number; fragment: string | null };

  /**
   * Inicios de capítulo ordenados. Un capítulo es una entrada de primer nivel
   * del índice (las subsecciones no cuentan); sin índice, cada documento del
   * spine. En el documento visible la página del ancla se mide en vivo; en
   * los demás se usa la paginación completa si ya está calculada (si no, se
   * toma el principio del documento).
   */
  function chapterStarts(): ChapterStart[] {
    const starts: ChapterStart[] = [];
    toc.forEach((entry, index) => {
      const target = tocSpine[index];
      if (entry.level !== 0 || target === -1) return;
      const at = !entry.fragment
        ? 0
        : target === chapter
          ? pageOfFragment(entry.fragment)
          : (pagination?.toc[index]?.page ?? 0);
      starts.push({ spine: target, page: at, fragment: entry.fragment });
    });
    if (starts.length === 0)
      return spine.map((_, index) => ({ spine: index, page: 0, fragment: null }));
    return starts.sort((a, b) => a.spine - b.spine || a.page - b.page);
  }

  async function goToStart(start: ChapterStart) {
    if (start.spine === chapter) {
      page = start.page;
      scrollToPage();
    } else {
      await loadChapter(start.spine, { fragment: start.fragment });
    }
  }

  /** Salta al inicio del capítulo siguiente; si no hay más, al final del libro. */
  async function nextChapter() {
    if (loading) return;
    const target = chapterStarts().find((s) => s.spine > chapter || (s.spine === chapter && s.page > page));
    if (target) await goToStart(target);
    else if (chapter < spine.length - 1 || page < pages - 1) await loadChapter(spine.length - 1, { last: true });
  }

  /**
   * Salta al inicio del capítulo actual o, si ya está en él, al del anterior.
   * Antes del primer capítulo (portada, créditos…) lleva al principio del
   * libro.
   */
  async function previousChapter() {
    if (loading) return;
    const target = chapterStarts().findLast((s) => s.spine < chapter || (s.spine === chapter && s.page < page));
    if (target) await goToStart(target);
    else if (chapter > 0 || page > 0) await goToStart({ spine: 0, page: 0, fragment: null });
  }

  async function goToHref(href: string, fragment: string | null) {
    const index = spineIndex.get(href) ?? -1;
    if (index === -1) return;
    panel = null;
    if (index === chapter && !loading) {
      page = fragment ? pageOfFragment(fragment) : 0;
      scrollToPage();
    } else {
      await loadChapter(index, { fragment });
    }
  }

  /** Enlace pulsado dentro del libro: navegación interna o bloqueo si es externo. */
  function onLinkClick(event: MouseEvent, anchor: HTMLAnchorElement) {
    event.preventDefault();
    const raw = anchor.getAttribute("href") ?? anchor.getAttribute("xlink:href");
    if (!raw) return;
    const url = new URL(raw, anchor.baseURI);
    const prefix = new URL(epubBase(book)).pathname;
    if (url.origin !== new URL(epubBase(book)).origin || !url.pathname.startsWith(prefix)) {
      toasts.show("info", "Enlace externo", "Los enlaces a internet no se abren desde el lector.");
      return;
    }
    const href = url.pathname.slice(prefix.length).split("/").map(decodeURIComponent).join("/");
    void goToHref(href, url.hash ? decodeURIComponent(url.hash.slice(1)) : null);
  }

  let wheelLocked = false;
  /**
   * Se registra una sola vez: los capítulos sustituyen el `documentElement`, pero
   * el `Document` del iframe es siempre el mismo.
   */
  function attachHandlers(doc: Document) {
    doc.addEventListener("keydown", onKeydown);
    doc.addEventListener("mousemove", showChrome);
    doc.addEventListener(
      "load",
      (event) => {
        // Las imágenes cambian el tamaño del contenido: se repagina al cargarlas.
        // Otros elementos (como <style>) también emiten `load` y no deben hacerlo.
        const target = event.target;
        if (target instanceof Element && (target.localName === "img" || target.localName === "image"))
          scheduleRelayout();
      },
      true,
    );
    doc.addEventListener(
      "wheel",
      (event) => {
        event.preventDefault();
        if (wheelLocked || Math.abs(event.deltaY) < 4) return;
        wheelLocked = true;
        setTimeout(() => (wheelLocked = false), WHEEL_LOCK_MS);
        void (event.deltaY > 0 ? next() : previous());
      },
      { passive: false },
    );
    doc.addEventListener("click", (event) => {
      const target = event.target as Element | null;
      const anchor = target?.closest?.("a[href], a[*|href]") as HTMLAnchorElement | null;
      if (anchor) {
        onLinkClick(event, anchor);
        return;
      }
      if (doc.getSelection()?.toString()) return;
      const x = event.clientX / pageWidth();
      if (x < 0.25) void previous();
      else if (x > 0.75) void next();
      else toggleChrome();
    });
  }

  // ---------- Interfaz ----------

  let hideTimer: ReturnType<typeof setTimeout> | undefined;
  let pointerOverChrome = false;
  function showChrome() {
    chromeVisible = true;
    clearTimeout(hideTimer);
    hideTimer = setTimeout(() => {
      if (!pointerOverChrome && panel === null) chromeVisible = false;
    }, CHROME_HIDE_MS);
  }

  function toggleChrome() {
    if (chromeVisible) {
      clearTimeout(hideTimer);
      chromeVisible = false;
      panel = null;
    } else showChrome();
  }

  $effect(() => {
    showChrome();
    return () => clearTimeout(hideTimer);
  });

  const appWindow = getCurrentWindow();
  async function toggleFullscreen() {
    const target = !nav.fullscreen;
    try {
      await appWindow.setFullscreen(target);
      nav.fullscreen = target;
    } catch (error) {
      toasts.show("error", "No se pudo cambiar a pantalla completa", errorMessage(error));
    }
  }

  async function back() {
    if (nav.fullscreen) await toggleFullscreen();
    nav.closeReader();
  }

  function onKeydown(event: KeyboardEvent) {
    const key = event.key;
    if (event.ctrlKey && key.toLowerCase() === "d") void toggleBookmark();
    else if (event.ctrlKey && key === "ArrowRight") void nextChapter();
    else if (event.ctrlKey && key === "ArrowLeft") void previousChapter();
    else if (key === "ArrowRight" || key === "PageDown" || (key === " " && !event.shiftKey)) void next();
    else if (key === "ArrowLeft" || key === "PageUp" || (key === " " && event.shiftKey)) void previous();
    else if (key === "Home") void loadChapter(0);
    else if (key === "End") void loadChapter(spine.length - 1, { last: true });
    else if (key === "F11") void toggleFullscreen();
    else if (key === "Escape") {
      if (panel) panel = null;
      else void (nav.fullscreen ? toggleFullscreen() : back());
    } else return;
    event.preventDefault();
  }

  // ---------- Marcadores ----------

  const here = $derived({ type: "epub" as const, spine: chapter, position: pages > 1 ? page / pages : 0 });
  const marked = $derived(ready && bookmarks.find(here) !== undefined);

  async function toggleBookmark() {
    if (!ready) return;
    const place = currentToc?.title ?? `Capítulo ${chapter + 1}`;
    await bookmarks.toggle(here, percent, `${place} · página ${page + 1}`);
  }

  async function jumpTo(bookmark: Bookmark) {
    if (bookmark.locator.type !== "epub") return;
    panel = null;
    const { spine: target, position } = bookmark.locator;
    if (target === chapter && !loading) {
      page = Math.min(pages - 1, Math.floor(position * pages + 1e-6));
      scrollToPage();
    } else {
      await loadChapter(target, { position });
    }
  }

  /** Índice lateral abierto: solo lo cierra su botón y empieza cerrado en cada documento. */
  let tocOpen = $state(false);
  const showToc = $derived(tocOpen && toc.length > 0);

  function togglePanel(which: "style" | "bookmarks") {
    panel = panel === which ? null : which;
    showChrome();
  }

  const percentLabel = $derived(`${Math.round(percent * 100)} %`);
  const srcdoc = "<!DOCTYPE html><html><head></head><body></body></html>";
</script>

<svelte:window onkeydown={onKeydown} />

<div
  class="reader theme-{style.theme}"
  class:chrome-hidden={!chromeVisible}
  style:--page-bg={colors.bg}
  style:--page-fg={colors.fg}
  style:color-scheme={style.theme === "dark" ? "dark" : "light"}
  onmousemove={showChrome}
  role="application"
  aria-label="Lector de libros"
>
  <div
    class="toolbar"
    role="toolbar"
    tabindex="-1"
    aria-label="Herramientas del lector"
    onmouseenter={() => (pointerOverChrome = true)}
    onmouseleave={() => (pointerOverChrome = false)}
  >
    <button class="tool" onclick={back} aria-label="Volver a la biblioteca" title="Volver (Esc)">
      <span class="icon" aria-hidden="true">&#xE72B;</span>
    </button>
    <div class="title">
      <strong>{book.title}</strong>
      <span>{currentToc?.title ?? book.author ?? ""}</span>
    </div>
    <button
      class="tool"
      class:selected={showToc}
      aria-expanded={showToc}
      onclick={() => (tocOpen = !tocOpen)}
      aria-label="Índice"
      title="Índice"
      disabled={toc.length === 0}
    >
      <span class="icon" aria-hidden="true">&#xE8FD;</span>
    </button>
    <button
      class="tool"
      class:selected={panel === "bookmarks" || marked}
      aria-expanded={panel === "bookmarks"}
      onclick={() => togglePanel("bookmarks")}
      aria-label="Marcadores"
      title="Marcadores (Ctrl+D marca la posición actual)"
    >
      <span class="icon" aria-hidden="true">{marked ? "\uE735" : "\uE734"}</span>
    </button>
    <button
      class="tool"
      class:selected={panel === "style"}
      onclick={() => togglePanel("style")}
      aria-label="Aspecto del texto"
      title="Aspecto del texto"
    >
      <span class="text-icon" aria-hidden="true">Aa</span>
    </button>
    <button
      class="tool"
      onclick={toggleFullscreen}
      aria-label={nav.fullscreen ? "Salir de pantalla completa" : "Pantalla completa"}
      title="Pantalla completa (F11)"
    >
      <span class="icon" aria-hidden="true">{nav.fullscreen ? "\uE73F" : "\uE740"}</span>
    </button>
  </div>

  {#if panel === "bookmarks"}
    <div class="panel" role="dialog" aria-label="Marcadores">
      <h2>Marcadores</h2>
      <BookmarksPanel list={bookmarks} {marked} ontoggle={() => void toggleBookmark()} onjump={(b) => void jumpTo(b)} />
    </div>
  {:else if panel === "style"}
    <div class="panel style" role="dialog" aria-label="Aspecto del texto">
      <h2>Aspecto</h2>
      <div class="row themes" role="radiogroup" aria-label="Tema">
        {#each themes as theme (theme.value)}
          <button
            role="radio"
            aria-checked={style.theme === theme.value}
            class="swatch swatch-{theme.value}"
            class:selected={style.theme === theme.value}
            onclick={() => epubStyle.update({ theme: theme.value })}
          >
            {theme.label}
          </button>
        {/each}
      </div>

      <label class="row">
        <span>Fuente</span>
        <select
          value={style.font}
          onchange={(e) => epubStyle.update({ font: (e.currentTarget as HTMLSelectElement).value as EpubStyle["font"] })}
        >
          <option value="original">Del libro</option>
          <option value="serif">Serif (Georgia)</option>
          <option value="sans">Sans (Segoe UI)</option>
        </select>
      </label>

      <div class="row">
        <span>Tamaño</span>
        <div class="stepper">
          <button
            aria-label="Reducir texto"
            disabled={style.fontSize <= FONT_SIZE.min}
            onclick={() => epubStyle.update({ fontSize: style.fontSize - FONT_SIZE.step })}>A−</button
          >
          <output>{style.fontSize} %</output>
          <button
            aria-label="Ampliar texto"
            disabled={style.fontSize >= FONT_SIZE.max}
            onclick={() => epubStyle.update({ fontSize: style.fontSize + FONT_SIZE.step })}>A+</button
          >
        </div>
      </div>

      <div class="row">
        <span>Interlineado</span>
        <div class="stepper">
          <button
            aria-label="Reducir interlineado"
            disabled={style.lineHeight <= LINE_HEIGHT.min + 1e-9}
            onclick={() => epubStyle.update({ lineHeight: Math.round((style.lineHeight - LINE_HEIGHT.step) * 10) / 10 })}
            >−</button
          >
          <output>{style.lineHeight.toFixed(1)}</output>
          <button
            aria-label="Aumentar interlineado"
            disabled={style.lineHeight >= LINE_HEIGHT.max - 1e-9}
            onclick={() => epubStyle.update({ lineHeight: Math.round((style.lineHeight + LINE_HEIGHT.step) * 10) / 10 })}
            >+</button
          >
        </div>
      </div>

      <div class="row" role="radiogroup" aria-label="Márgenes">
        <span>Márgenes</span>
        <div class="segmented">
          {#each MARGINS as option (option.value)}
            <button
              role="radio"
              aria-checked={style.margin === option.value}
              class:selected={style.margin === option.value}
              onclick={() => epubStyle.update({ margin: option.value })}>{option.label}</button
            >
          {/each}
        </div>
      </div>
    </div>
  {/if}

  <div class="body">
    {#if showToc}
      <aside class="toc-side" aria-label="Índice">
        <h2>Índice</h2>
        <TocPanel
          items={tocItems}
          current={currentTocIndex}
          onselect={(index) => void goToHref(toc[index].href, toc[index].fragment)}
        />
        {#if pagination === null}
          <p class="note">Calculando páginas…</p>
        {/if}
      </aside>
    {/if}

    <div class="page-area">
      <iframe
        bind:this={frame}
        bind:clientWidth={frameWidth}
        bind:clientHeight={frameHeight}
        title="Contenido de {book.title}"
        sandbox="allow-same-origin"
        {srcdoc}
      ></iframe>
      <iframe
        bind:this={measureFrame}
        class="measure"
        style:width="{frameWidth}px"
        style:height="{frameHeight}px"
        title="Paginación"
        aria-hidden="true"
        tabindex="-1"
        sandbox="allow-same-origin"
        {srcdoc}
      ></iframe>
      {#if loading}
        <div class="status"><span class="spinner" aria-hidden="true"></span></div>
      {/if}
    </div>
  </div>

  <div
    class="footer"
    role="toolbar"
    tabindex="-1"
    aria-label="Navegación"
    onmouseenter={() => (pointerOverChrome = true)}
    onmouseleave={() => (pointerOverChrome = false)}
  >
    <button
      class="tool"
      onclick={previousChapter}
      disabled={chapter === 0 && page === 0}
      aria-label="Capítulo anterior"
      title="Inicio del capítulo o capítulo anterior (Ctrl+←)"
    >
      <span class="icon double" aria-hidden="true">&#xE76B;&#xE76B;</span>
    </button>
    <button class="tool" onclick={previous} aria-label="Página anterior" title="Página anterior (←)">
      <span class="icon" aria-hidden="true">&#xE76B;</span>
    </button>
    <div class="progress" aria-hidden="true"><span style:width="{percent * 100}%"></span></div>
    <button class="tool" onclick={next} aria-label="Página siguiente" title="Página siguiente (→)">
      <span class="icon" aria-hidden="true">&#xE76C;</span>
    </button>
    <button
      class="tool"
      onclick={nextChapter}
      disabled={chapter === spine.length - 1 && page === pages - 1}
      aria-label="Capítulo siguiente"
      title="Capítulo siguiente (Ctrl+→)"
    >
      <span class="icon double" aria-hidden="true">&#xE76C;&#xE76C;</span>
    </button>
    {#if globalPage !== null && totalPages !== null}
      <span class="counter" title="Página {page + 1} de {pages} en este capítulo">
        {globalPage}/{totalPages} · {percentLabel}
      </span>
    {:else}
      <span class="counter" title="Página {page + 1} de {pages} en este capítulo (calculando las del libro)">
        {page + 1}/{pages} · {percentLabel}
      </span>
    {/if}
  </div>
</div>

<style>
  .reader {
    position: relative;
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    background: var(--page-bg);
    color: var(--page-fg);
    --chrome-bg: color-mix(in srgb, var(--page-bg) 92%, var(--page-fg) 8%);
    --chrome-hover: color-mix(in srgb, var(--page-fg) 10%, transparent);
    --chrome-line: color-mix(in srgb, var(--page-fg) 12%, transparent);
    --chrome-muted: color-mix(in srgb, var(--page-fg) 60%, transparent);
  }

  .toolbar,
  .footer {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 6px 12px;
    background: var(--chrome-bg);
    flex-shrink: 0;
    transition: opacity 200ms var(--ease);
  }

  .toolbar {
    border-bottom: 1px solid var(--chrome-line);
  }

  .footer {
    border-top: 1px solid var(--chrome-line);
  }

  /* La barra se atenúa pero conserva su espacio: así la paginación no cambia al ocultarla. */
  .chrome-hidden .toolbar,
  .chrome-hidden .footer {
    opacity: 0;
  }

  .title {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    line-height: 18px;
  }

  .title strong,
  .title span {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .title span {
    font-size: 12px;
    color: var(--chrome-muted);
  }

  .tool {
    min-width: 36px;
    height: 34px;
    padding: 0 8px;
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: inherit;
    font-size: 14px;
  }

  .tool:hover {
    background: var(--chrome-hover);
  }

  .tool.selected {
    background: var(--chrome-hover);
    color: var(--accent);
  }

  .tool:disabled {
    opacity: 0.35;
  }

  /* Dos chevrones solapados: «saltar capítulo». */
  .icon.double {
    letter-spacing: -0.55em;
    padding-right: 0.55em;
  }

  .text-icon {
    font-family: Georgia, serif;
    font-weight: 600;
  }

  .page-area {
    position: relative;
    flex: 1;
    min-width: 0;
    min-height: 0;
    padding: 28px 0;
  }

  iframe {
    display: block;
    width: 100%;
    height: 100%;
    border: none;
    background: var(--page-bg);
    color-scheme: normal;
  }

  .status {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    pointer-events: none;
    background: var(--page-bg);
  }

  .spinner {
    width: 28px;
    height: 28px;
    border-radius: 50%;
    border: 3px solid var(--chrome-line);
    border-top-color: var(--accent);
    animation: spin 800ms linear infinite;
  }

  .progress {
    flex: 1;
    height: 4px;
    border-radius: 2px;
    background: var(--chrome-line);
    overflow: hidden;
  }

  .progress span {
    display: block;
    height: 100%;
    background: var(--accent);
  }

  .counter {
    min-width: 96px;
    text-align: right;
    font-size: 12px;
    font-variant-numeric: tabular-nums;
    color: var(--chrome-muted);
  }

  .panel {
    position: absolute;
    top: 48px;
    right: 12px;
    z-index: 3;
    width: 340px;
    max-height: calc(100% - 110px);
    overflow-y: auto;
    padding: 12px;
    border-radius: var(--radius-md);
    border: 1px solid var(--chrome-line);
    background: var(--chrome-bg);
    color: var(--page-fg);
    box-shadow: 0 12px 32px rgba(0, 0, 0, 0.22);
    --panel-hover: var(--chrome-hover);
    --panel-line: var(--chrome-line);
  }

  .panel h2 {
    margin: 0 0 8px;
    font-size: 14px;
    font-weight: 600;
  }

  /* Índice lateral (opcional) y página en fila: el índice no tapa el texto. */
  .body {
    flex: 1;
    min-height: 0;
    display: flex;
  }

  .toc-side {
    flex: 0 0 300px;
    min-width: 0;
    overflow-y: auto;
    padding: 12px 8px;
    border-right: 1px solid var(--chrome-line);
    background: var(--chrome-bg);
    --panel-hover: var(--chrome-hover);
    --panel-line: var(--chrome-line);
  }

  .toc-side h2 {
    margin: 0 4px 8px;
    font-size: 14px;
    font-weight: 600;
  }

  .toc-side .note {
    margin: 8px 4px 0;
    font-size: 12px;
    color: var(--chrome-muted);
  }

  /* Fuera de la vista pero con layout real (visibility conserva el tamaño). */
  iframe.measure {
    position: absolute;
    top: 0;
    left: 0;
    visibility: hidden;
    pointer-events: none;
  }

  .style .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    margin-top: 12px;
  }

  .themes {
    display: grid !important;
    grid-template-columns: repeat(3, 1fr);
  }

  .swatch {
    height: 44px;
    border-radius: var(--radius-md);
    border: 2px solid transparent;
    font-size: 13px;
  }

  .swatch.selected {
    border-color: var(--accent);
  }

  .swatch-paper {
    background: #fbfaf7;
    color: #1f1f1f;
  }

  .swatch-sepia {
    background: #f4ecd8;
    color: #4a3b28;
  }

  .swatch-dark {
    background: #1b1b1f;
    color: #dcdcdc;
  }

  .style select,
  .stepper button,
  .segmented button {
    height: 30px;
    padding: 0 10px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--chrome-line);
    background: transparent;
    color: inherit;
  }

  /* La lista desplegable es nativa: sin color de fondo explícito usa el del
     sistema (oscuro), y el texto debe usar el del tema. */
  .style select option {
    background-color: var(--page-bg);
    color: var(--page-fg);
  }

  .stepper,
  .segmented {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .stepper output {
    min-width: 52px;
    text-align: center;
    font-variant-numeric: tabular-nums;
  }

  .stepper button:disabled {
    opacity: 0.35;
  }

  .segmented button.selected {
    border-color: var(--accent);
    color: var(--accent);
  }

  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
</style>
