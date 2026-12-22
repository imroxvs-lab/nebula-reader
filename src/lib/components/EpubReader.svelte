<script lang="ts">
  import { untrack } from "svelte";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { api, epubBase, epubUrl, errorMessage } from "#lib/api.ts";
  import { FONT_SIZE, LAYOUT_OPTIONS, LINE_HEIGHT, MARGINS, epubStyle } from "#lib/stores/epubStyle.svelte.ts";
  import { BookmarkList } from "#lib/stores/bookmarks.svelte.ts";
  import { library } from "#lib/stores/library.svelte.ts";
  import { nav } from "#lib/stores/nav.svelte.ts";
  import { toasts } from "#lib/stores/toasts.svelte.ts";
  import { loadPagination, savePagination, type Pagination } from "#lib/pagination.ts";
  import { tocLookup, type TocPosition } from "#lib/toc.ts";
  import type { Book, Bookmark, EpubStyle, EpubTheme, SpineItem, TocEntry } from "#lib/types.ts";
  import BookmarksPanel from "./BookmarksPanel.svelte";
  import TocPanel, { type TocItem } from "./TocPanel.svelte";

  let { book }: { book: Book } = $props();

  const SAVE_DEBOUNCE_MS = 600;
  /** Espera tras un cambio de tamaño o estilo antes de repaginar el libro entero. */
  const MEASURE_DELAY_MS = 400;
  /** Tope de espera por las imágenes de un capítulo al medirlo. */
  const MEASURE_IMAGES_MS = 1500;
  /** Paginaciones completas que se recuerdan (distintos tamaños o estilos). */
  const MEASURE_CACHE_SIZE = 4;
  /**
   * Versión de las paginaciones guardadas en disco. Hay que subirla si cambia
   * algo que mueva el texto en modo paginado (`styleSheet`, `sanitize`…).
   */
  const PAGINATION_VERSION = 1;
  const CHROME_HIDE_MS = 3000;
  const WHEEL_LOCK_MS = 250;
  const STYLE_ID = "nebula-reader-style";
  /** En modo «Dos páginas», ancho mínimo para mostrar dos columnas (como un libro abierto). */
  const TWO_COLUMNS_FROM = 1000;
  /** Modo continuo: ancho máximo del texto, en `rem` (escala con el tamaño de letra). */
  const SCROLL_MAX_REM = 46;
  /** Modo continuo: pantallas de texto que se tienen cargadas por delante y por detrás. */
  const SCROLL_PRELOAD_SCREENS = 2;
  /**
   * Modo continuo: los capítulos más alejados de la vista que esto (en pantallas)
   * se descargan. Mayor que la precarga para que no se carguen y descarguen en bucle.
   */
  const SCROLL_KEEP_SCREENS = 4;
  /** Desplazamiento de las flechas arriba y abajo en modo continuo, en píxeles. */
  const SCROLL_LINE_PX = 48;
  const SECTION_CLASS = "nebula-chapter";
  const XLINK_NS = "http://www.w3.org/1999/xlink";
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
  /** Paginación completa del libro para el tamaño y estilo actuales. */
  let pagination = $state.raw<Pagination | null>(null);
  /** Capítulo al que corresponde `pages` (mientras carga otro, aún es el anterior). */
  let pagedChapter = $state(-1);
  /** El documento mostrado está en modo continuo (puede ir un instante por detrás del ajuste). */
  let continuous = $state(false);
  /** Modo continuo: fracción del capítulo actual en lo alto y en lo bajo de la vista. */
  let scrollTopFraction = $state(0);
  let scrollEndFraction = $state(0);
  /** Modo continuo: la vista está al principio o al final del libro. */
  let scrollAtStart = $state(true);
  let scrollAtEnd = $state(false);
  /** Modo continuo: entrada del índice según la posición real de los títulos. */
  let scrollTocIndex = $state(-1);

  const style = $derived(epubStyle.value);
  const colors = $derived(THEME_COLORS[style.theme]);
  /** Columnas de la paginación según la disposición elegida y el ancho del lector. */
  const columns = $derived(style.layout === "double" && frameWidth >= TWO_COLUMNS_FROM ? 2 : 1);
  /** Tamaño acumulado antes de cada documento; el último valor es el total. */
  const sizeOffsets = $derived.by(() => {
    const result = [0];
    for (const item of spine) result.push(result[result.length - 1] + Math.max(item.size, 1));
    return result;
  });

  /** Posición de lectura dentro del documento actual (0–1), la que se guarda. */
  const position = $derived(continuous ? scrollTopFraction : pages > 1 ? page / pages : 0);

  /** Fracción del libro leída hasta lo último visible. */
  const percent = $derived.by(() => {
    const total = sizeOffsets[sizeOffsets.length - 1];
    if (spine.length === 0 || total === 0) return 0;
    if (continuous && scrollAtEnd) return 1;
    const current = sizeOffsets[chapter + 1] - sizeOffsets[chapter];
    const read = continuous ? scrollEndFraction : (page + 1) / pages;
    return Math.min(1, (sizeOffsets[chapter] + read * current) / total);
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
  /**
   * Página del documento actual. En modo continuo no hay páginas: se usa la
   * equivalente de la paginación medida (de una columna).
   */
  const chapterPage = $derived.by(() => {
    if (!continuous) return page;
    const count = pagination?.chapters[chapter];
    // La posición de desplazamiento es un número entero de píxeles: sin la
    // tolerancia (1 % de página), saltar al inicio de una página daría la anterior.
    return count ? Math.min(count - 1, Math.floor(scrollTopFraction * count + 0.01)) : 0;
  });
  // Solo las páginas posteriores al capítulo visible se desplazan si las
  // imágenes tardías cambian su recuento respecto a la medición.
  const pageDelta = $derived(
    !continuous && pagination && pagedChapter === chapter ? pages - pagination.chapters[chapter] : 0,
  );
  const totalPages = $derived(offsets ? offsets[offsets.length - 1] + pageDelta : null);
  const globalPage = $derived(
    offsets && (continuous || pagedChapter === chapter) ? offsets[chapter] + chapterPage + 1 : null,
  );
  const atStart = $derived(continuous ? scrollAtStart : chapter === 0 && page === 0);
  const atEnd = $derived(continuous ? scrollAtEnd : chapter === spine.length - 1 && page === pages - 1);

  /**
   * Entrada del índice de la posición actual: la última que empieza en esta
   * página o antes. Sin paginación completa, solo se compara el capítulo.
   */
  const findSection = $derived(
    tocLookup(pagination?.toc ?? tocSpine.map((spine) => spine < 0 ? null : { spine, page: 0 })),
  );
  const currentTocIndex = $derived(continuous ? scrollTocIndex : findSection(chapter, chapterPage));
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
        // La disposición decide cómo se monta el documento: hay que conocerla antes.
        await epubStyle.load();
        await frameReady(() => frame, lifetime.signal);
        if (lifetime.signal.aborted) return;
        const doc = frameDoc();
        if (doc) attachHandlers(doc);
        await openAt(Math.min(start.spine, spine.length - 1), { position: start.position });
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
      scrollSession?.abort();
      stopObservingSections();
      void api.closeBook(id).catch(() => {});
    };
  });

  let pendingSave: (() => void) | null = null;
  $effect(() => {
    if (!ready) return;
    const id = book.id;
    const locator = { type: "epub" as const, spine: chapter, position };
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

  /**
   * Espera a `work` como mucho `ms`. Devuelve si terminó a tiempo. Libera el
   * temporizador al terminar o cancelar la espera.
   */
  async function waitForResources(work: Promise<unknown>, ms: number, signal: AbortSignal): Promise<boolean> {
    if (signal.aborted) return false;
    const stop = Promise.withResolvers<boolean>();
    const cancel = () => stop.resolve(false);
    const timer = setTimeout(cancel, ms);
    signal.addEventListener("abort", cancel, { once: true });
    try {
      return await Promise.race([work.then(() => true), stop.promise]);
    } finally {
      clearTimeout(timer);
      signal.removeEventListener("abort", cancel);
    }
  }

  /**
   * Espera a las hojas de estilo y fuentes, con un tope para no bloquear la
   * lectura. Devuelve si llegaron a tiempo.
   */
  async function settle(doc: Document, signal: AbortSignal): Promise<boolean> {
    const sheets = [...doc.querySelectorAll<HTMLLinkElement>('link[rel~="stylesheet"]')].map(
      (link) =>
        link.sheet
          ? Promise.resolve()
          : new Promise<void>((resolve) => {
              link.addEventListener("load", () => resolve(), { once: true });
              link.addEventListener("error", () => resolve(), { once: true });
            }),
    );
    return waitForResources(Promise.all(sheets).then(() => doc.fonts.ready), 1500, signal);
  }

  /**
   * Sustituye el contenido de `doc` por un documento del libro, saneado y con
   * el estilo paginado del lector.
   */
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
    applyStyle(doc, false);
  }

  /** Destino dentro de un documento: posición relativa, ancla o final. */
  type Target = { position?: number; fragment?: string | null; last?: boolean };

  /** Muestra un documento en la disposición actual (paginada o continua). */
  function openAt(index: number, target: Target = {}): Promise<void> {
    return style.layout === "scroll" ? openScroll(index, target) : loadChapter(index, target);
  }

  let chapterRequest: AbortController | undefined;
  async function loadChapter(index: number, target: Target = {}) {
    const doc = frameDoc();
    const item = spine[index];
    if (!doc || !item) return;
    scrollSession?.abort();
    stopObservingSections();
    scrollSession = undefined;
    chapterRequest?.abort();
    chapterRequest = new AbortController();
    const { signal } = chapterRequest;
    loading = true;
    try {
      await renderChapter(doc, item, signal);
      if (signal.aborted) return;
      continuous = false;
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

  function styleSheet(current: EpubStyle, scroll: boolean, columnCount: number): string {
    const margin = Math.round(current.margin);
    const font =
      current.font === "original"
        ? ""
        : `body, body *:not(code):not(pre):not(kbd):not(samp) { font-family: ${FONT_STACKS[current.font]} !important; }`;
    const layout = scroll
      ? // La tira se centra con un ancho máximo de lectura cómodo. Hay barra de
        // desplazamiento: el ancho se toma del documento (%), no de la ventana
        // (vw), que la incluye.
        `html { overflow-x: hidden !important; overflow-y: auto !important; overflow-anchor: none !important; }
         body { padding: 2rem max(${margin}px, calc((100% - ${SCROLL_MAX_REM}rem) / 2)) 40vh !important; }
         section.${SECTION_CLASS} { display: flow-root; }
         section.${SECTION_CLASS} + section.${SECTION_CLASS} { margin-top: 3rem; }`
      : // n columnas por página: ancho = (W − 2·n·M) / n y hueco 2·M, de modo que el
        // paso entre páginas es exactamente el ancho de la ventana (W).
        `html { height: 100% !important; overflow: hidden !important; }
         body {
           padding: 0 ${margin}px !important; height: 100vh !important;
           column-width: calc((100vw - ${margin * 2 * columnCount}px) / ${columnCount}) !important;
           column-gap: ${margin * 2}px !important; column-fill: auto !important;
         }`;
    return `
      html {
        margin: 0 !important; padding: 0 !important;
        font-size: ${current.fontSize}% !important;
        background: ${colors.bg} !important;
      }
      body {
        margin: 0 !important; box-sizing: border-box !important;
        max-width: none !important; min-width: 0 !important;
        background: ${colors.bg} !important; color: ${colors.fg} !important;
        line-height: ${current.lineHeight} !important;
        overflow-wrap: break-word; hyphens: auto; -webkit-font-smoothing: antialiased;
      }
      ${layout}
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

  function applyStyle(doc: Document, scroll: boolean) {
    const head = doc.head ?? doc.documentElement;
    let element = doc.getElementById(STYLE_ID);
    if (!element) {
      element = doc.createElement("style");
      element.id = STYLE_ID;
    }
    // Siempre al final, para tener prioridad sobre las hojas del libro.
    if (head.lastElementChild !== element) head.appendChild(element);
    const css = styleSheet(style, scroll, columns);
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

  /**
   * Espera a las imágenes del documento (cambian su altura), con un tope.
   * Devuelve si llegaron a tiempo.
   */
  async function imagesSettled(doc: Document, signal: AbortSignal): Promise<boolean> {
    const pending = [...doc.images]
      .filter((image) => !image.complete)
      .map(
        (image) =>
          new Promise<void>((resolve) => {
            image.addEventListener("load", () => resolve(), { once: true });
            image.addEventListener("error", () => resolve(), { once: true });
          }),
      );
    if (pending.length === 0) return true;
    return waitForResources(Promise.all(pending), MEASURE_IMAGES_MS, signal);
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
    // Con recursos que no llegaron a tiempo el recuento puede ser corto: sirve
    // para esta sesión, pero no se guarda.
    let reliable = true;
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
        const styled = await settle(doc, signal);
        if (signal.aborted) return;
        const illustrated = await imagesSettled(doc, signal);
        if (signal.aborted) return;
        reliable &&= styled && illustrated;
        count = countPages(doc);
      } catch {
        if (signal.aborted) return;
        reliable = false;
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
    if (reliable) savePagination(localStorage, storedKey(key), pagination);
    remember(key, pagination);
  }

  function remember(key: string, value: Pagination) {
    measured.delete(key);
    measured.set(key, value);
    if (measured.size > MEASURE_CACHE_SIZE) measured.delete(measured.keys().next().value ?? "");
  }

  /**
   * Clave de una paginación en disco. Además del tamaño y el estilo (`key`),
   * identifica el contenido del libro, la escala de la pantalla y la versión del
   * navegador, que también pueden mover el texto.
   */
  function storedKey(key: string): string {
    const content = [book.id, book.addedAt, sizeOffsets[sizeOffsets.length - 1]];
    return [PAGINATION_VERSION, ...content, devicePixelRatio, navigator.userAgent, key].join("|");
  }

  /**
   * Paginaciones recientes por tamaño y estilo. Abrir o cerrar el índice
   * lateral cambia el ancho de la página: así no se recalcula cada vez.
   */
  const measured = new Map<string, Pagination>();

  // Se pagina el libro al abrirlo (salvo que ya se hiciera en otra sesión) y
  // cuando cambia algo que mueve el texto (tamaño del lector, fuente, tamaño,
  // interlineado o márgenes; no el tema).
  $effect(() => {
    if (!ready || !measureFrame || frameWidth === 0 || frameHeight === 0) return;
    void spine;
    void toc;
    // En modo continuo se mide con una columna: la clave depende de las columnas, no del modo.
    const key = [frameWidth, frameHeight, style.font, style.fontSize, style.lineHeight, style.margin, columns].join("|");
    const cached = untrack(
      () => measured.get(key) ?? loadPagination(localStorage, storedKey(key), spine.length, toc.length),
    );
    pagination = cached;
    if (cached) return remember(key, cached);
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
    if (continuous) {
      captureAnchor(doc);
      applyStyle(doc, true);
      requestAnimationFrame(() => {
        restoreAnchor(doc, true);
        updateScrollState();
      });
      return;
    }
    const at = pages > 1 ? page / pages : 0;
    applyStyle(doc, false);
    requestAnimationFrame(() => {
      paginate();
      page = Math.min(pages - 1, Math.floor(at * pages + 1e-6));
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
    void columns;
    untrack(relayout);
  });

  // Cambio entre paginado y continuo: se reconstruye el documento en la misma posición.
  $effect(() => {
    const scroll = style.layout === "scroll";
    if (!ready) return;
    untrack(() => {
      if (scroll !== continuous) void openAt(chapter, { position });
    });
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

  // ---------- Desplazamiento continuo ----------
  //
  // El libro se muestra como una tira: cada documento del spine es una
  // <section> dentro del mismo <body>. Solo se tiene cargada una ventana de
  // capítulos alrededor de la vista; al desplazarse se añaden por arriba y por
  // abajo y se descargan los lejanos. El ancla de lectura (un elemento visible)
  // mantiene la posición cuando cambia el contenido por encima de la vista.

  /** Sesión del modo continuo: se cancela al reconstruir el documento o salir del modo. */
  let scrollSession: AbortController | undefined;
  /** Hojas de estilo ya añadidas al documento continuo (cada capítulo puede repetirlas). */
  const continuousSheets = new Set<string>();
  /**
   * Elemento visible en lo alto de la vista, su posición y el desplazamiento con
   * el que se tomó: si este cambia, se movió el lector y no hay que compensar.
   */
  let scrollAnchor: { element: Element; top: number; scrollTop: number } | null = null;
  /**
   * Vigila la altura de los capítulos de la tira. Chromium recoloca el texto en
   * cuanto conoce el tamaño de una imagen, antes de su evento `load`; solo un
   * observador de tamaño permite compensarlo antes de que se vea.
   */
  let sectionObserver: ResizeObserver | undefined;
  let windowBusy = false;

  function observeSection(section: HTMLElement) {
    sectionObserver ??= new ResizeObserver(() => {
      const doc = frameDoc();
      if (doc && continuous) restoreAnchor(doc);
    });
    sectionObserver.observe(section);
  }

  function stopObservingSections() {
    sectionObserver?.disconnect();
    sectionObserver = undefined;
  }

  function sectionList(doc: Document): HTMLElement[] {
    return [...doc.querySelectorAll<HTMLElement>(`body > section.${SECTION_CLASS}`)];
  }

  function sectionSpine(section: HTMLElement): number {
    return Number(section.dataset.spine);
  }

  function findSectionFor(doc: Document, index: number): HTMLElement | undefined {
    return doc.querySelector<HTMLElement>(`body > section.${SECTION_CLASS}[data-spine="${index}"]`) ?? undefined;
  }

  function findInSection(section: HTMLElement, fragment: string): Element | null {
    const escaped = CSS.escape(fragment);
    return section.querySelector(`[id="${escaped}"]`) ?? section.querySelector(`[name="${escaped}"]`);
  }

  /** Posición vertical de un destino si su documento está cargado; `null` si no. */
  function targetY(doc: Document, index: number, target: Target): number | null {
    const section = findSectionFor(doc, index);
    const scroller = doc.scrollingElement;
    if (!section || !scroller) return null;
    const element = target.fragment ? findInSection(section, target.fragment) : null;
    if (element) return element.getBoundingClientRect().top + scroller.scrollTop;
    if (target.last) return section.offsetTop + section.offsetHeight - scroller.clientHeight;
    return section.offsetTop + (target.position ?? 0) * section.offsetHeight;
  }

  /** Va a un destino: directamente si está cargado; si no, se reconstruye la tira a su alrededor. */
  async function scrollToTarget(index: number, target: Target = {}) {
    const doc = frameDoc();
    const y = doc ? targetY(doc, index, target) : null;
    if (doc?.scrollingElement && y !== null) {
      doc.scrollingElement.scrollTop = Math.max(0, y);
      updateScrollState();
    } else {
      await openScroll(index, target);
    }
  }

  function captureAnchor(doc: Document) {
    const view = doc.defaultView;
    let element = view ? doc.elementFromPoint(view.innerWidth / 2, 8) : null;
    // En los márgenes (fuera del texto) el ancla es la sección visible en lo alto.
    if (!element?.closest(`section.${SECTION_CLASS}`))
      element = sectionList(doc).find((section) => section.getBoundingClientRect().bottom > 0) ?? null;
    const scrollTop = doc.scrollingElement?.scrollTop ?? 0;
    scrollAnchor = element ? { element, top: element.getBoundingClientRect().top, scrollTop } : null;
  }

  /** Aplica `mutate` sin que se mueva `reference` en pantalla (contenido añadido o quitado encima). */
  function keepInPlace(doc: Document, reference: Element, mutate: () => void) {
    const before = reference.getBoundingClientRect().top;
    mutate();
    const delta = reference.getBoundingClientRect().top - before;
    const scroller = doc.scrollingElement;
    if (scroller && Math.abs(delta) >= 1) scroller.scrollTop += delta;
    captureAnchor(doc);
  }

  /** Devuelve el ancla a su sitio si el contenido se movió sin que se desplazara el lector. */
  function restoreAnchor(doc: Document, force = false) {
    const scroller = doc.scrollingElement;
    if (!scrollAnchor?.element.isConnected || !scroller) return;
    if (!force && Math.abs(scroller.scrollTop - scrollAnchor.scrollTop) >= 1) return;
    const delta = scrollAnchor.element.getBoundingClientRect().top - scrollAnchor.top;
    if (Math.abs(delta) < 1) return;
    scroller.scrollTop += delta;
    scrollAnchor.scrollTop = scroller.scrollTop;
  }

  /**
   * Las rutas relativas del capítulo se vuelven absolutas: en la tira conviven
   * capítulos de carpetas distintas y no puede haber un `<base>` por capítulo.
   */
  function absolutizeUrls(source: Document, base: string) {
    const resolve = (value: string) => {
      try {
        return new URL(value.trim(), base).href;
      } catch {
        return value;
      }
    };
    for (const element of source.querySelectorAll("*")) {
      for (const name of ["src", "href", "poster"]) {
        const value = element.getAttribute(name);
        if (value !== null) element.setAttribute(name, resolve(value));
      }
      const xlink = element.getAttributeNS(XLINK_NS, "href");
      if (xlink !== null) element.setAttributeNS(XLINK_NS, "xlink:href", resolve(xlink));
      const srcset = element.getAttribute("srcset");
      if (srcset !== null) {
        const candidates = srcset.split(",").map((candidate) => {
          const [url, ...descriptor] = candidate.trim().split(/\s+/);
          return [resolve(url), ...descriptor].join(" ");
        });
        element.setAttribute("srcset", candidates.join(", "));
      }
    }
  }

  /** Añade al documento continuo las hojas de estilo del capítulo que aún no estén. */
  function adoptStyles(doc: Document, source: Document, base: string) {
    const ours = doc.getElementById(STYLE_ID);
    for (const node of source.querySelectorAll('link[rel~="stylesheet"], style')) {
      const isLink = node.localName === "link";
      let key: string;
      let copy: Element;
      if (isLink) {
        key = `link:${node.getAttribute("href")}`;
        copy = doc.createElement("link");
        copy.setAttribute("rel", "stylesheet");
        copy.setAttribute("href", node.getAttribute("href") ?? "");
      } else {
        // Las url() de un <style> son relativas al capítulo.
        const css = (node.textContent ?? "").replace(
          /url\(\s*(['"]?)([^'")]+)\1\s*\)/g,
          (match, _quote: string, url: string) => {
            try {
              return `url("${new URL(url, base).href}")`;
            } catch {
              return match;
            }
          },
        );
        key = `style:${css}`;
        copy = doc.createElement("style");
        copy.textContent = css;
      }
      if (continuousSheets.has(key)) continue;
      continuousSheets.add(key);
      doc.head.insertBefore(copy, ours);
    }
  }

  /** Crea la <section> de un documento del spine. Si no se puede leer, deja un aviso en su lugar. */
  async function buildSection(doc: Document, index: number, signal: AbortSignal): Promise<HTMLElement> {
    const item = spine[index];
    const section = doc.createElement("section");
    section.className = SECTION_CLASS;
    section.dataset.spine = String(index);
    try {
      const source = await fetchChapter(item.href, signal);
      signal.throwIfAborted();
      sanitize(source);
      const base = epubBase(book) + item.href.split("/").map(encodeURIComponent).join("/");
      absolutizeUrls(source, base);
      adoptStyles(doc, source, base);
      const body = source.body ?? source.querySelector("body");
      if (body) {
        // Las clases y estilos del <body> del capítulo pasan a su sección.
        const bodyClass = body.getAttribute("class");
        if (bodyClass) section.className += ` ${bodyClass}`;
        for (const name of ["style", "lang", "dir"]) {
          const value = body.getAttribute(name);
          if (value !== null) section.setAttribute(name, value);
        }
        for (const node of body.childNodes) section.append(doc.importNode(node, true));
      }
    } catch (error) {
      if (signal.aborted) throw error;
      const notice = doc.createElement("p");
      notice.textContent = "No se pudo mostrar este capítulo.";
      section.append(notice);
    }
    return section;
  }

  /** Monta la tira a partir del documento `index` y coloca la vista en `target`. */
  async function openScroll(index: number, target: Target = {}) {
    const doc = frameDoc();
    if (!doc || !spine[index]) return;
    chapterRequest?.abort();
    scrollSession?.abort();
    scrollSession = new AbortController();
    const { signal } = scrollSession;
    loading = true;
    try {
      const html = doc.createElement("html");
      html.append(doc.createElement("head"), doc.createElement("body"));
      doc.replaceChild(html, doc.documentElement);
      continuousSheets.clear();
      stopObservingSections();
      applyStyle(doc, true);
      const section = await buildSection(doc, index, signal);
      if (signal.aborted) return;
      doc.body.append(section);
      observeSection(section);
      continuous = true;
      chapter = index;
      await settle(doc, signal);
      if (signal.aborted) return;
      const y = targetY(doc, index, target);
      if (doc.scrollingElement && y !== null) doc.scrollingElement.scrollTop = Math.max(0, y);
      updateScrollState();
    } catch (error) {
      if (!signal.aborted) toasts.show("error", "No se pudo mostrar el capítulo", errorMessage(error));
    } finally {
      if (!signal.aborted) loading = false;
    }
  }

  let scrollFrame = 0;
  function scheduleScrollUpdate() {
    if (scrollFrame) return;
    scrollFrame = requestAnimationFrame(() => {
      scrollFrame = 0;
      updateScrollState();
    });
  }

  /**
   * Entrada del índice de la posición actual en modo continuo, por la posición
   * real de cada título: la de más abajo que ya está en el primer cuarto de la
   * vista. Si ninguna del capítulo lo está, la última de los capítulos anteriores.
   */
  function visibleTocEntry(section: HTMLElement, height: number): number {
    const index = sectionSpine(section);
    let found = -1;
    let foundTop = -Infinity;
    tocSpine.forEach((target, entry) => {
      if (target !== index) return;
      const fragment = toc[entry].fragment;
      const element = fragment ? findInSection(section, fragment) : section;
      const top = element?.getBoundingClientRect().top;
      if (top !== undefined && top <= height / 4 && top >= foundTop) {
        found = entry;
        foundTop = top;
      }
    });
    return found !== -1 ? found : findSection(index, -1);
  }

  /** Recalcula el capítulo y la posición visibles y amplía o recorta la ventana de capítulos. */
  function updateScrollState() {
    const doc = frameDoc();
    const scroller = doc?.scrollingElement;
    if (!doc || !scroller || !continuous) return;
    // Antes de tomar el ancla nueva se corrige lo que se haya movido sin desplazar
    // el lector (p. ej. una imagen que acaba de conocer su tamaño): esta llamada
    // puede llegar en el mismo fotograma que el cambio, antes que el observador.
    restoreAnchor(doc);
    const top = scroller.scrollTop;
    const height = scroller.clientHeight;
    const loaded = sectionList(doc);
    const current = loaded.find((section) => section.offsetTop + section.offsetHeight > top + 1) ?? loaded.at(-1);
    if (current) {
      const size = Math.max(current.offsetHeight, 1);
      chapter = sectionSpine(current);
      scrollTopFraction = Math.min(1, Math.max(0, (top - current.offsetTop) / size));
      scrollEndFraction = Math.min(1, Math.max(0, (top + height - current.offsetTop) / size));
      scrollTocIndex = visibleTocEntry(current, height);
    }
    scrollAtStart = top <= 0 && loaded.length > 0 && sectionSpine(loaded[0]) === 0;
    scrollAtEnd =
      top + height >= scroller.scrollHeight - 2 &&
      loaded.length > 0 &&
      sectionSpine(loaded[loaded.length - 1]) === spine.length - 1;
    captureAnchor(doc);
    void ensureWindow();
  }

  /** Carga capítulos hasta cubrir la precarga por arriba y por abajo, y descarga los lejanos. */
  async function ensureWindow() {
    const session = scrollSession;
    if (windowBusy || !session) return;
    const { signal } = session;
    windowBusy = true;
    let changed = false;
    try {
      for (;;) {
        const doc = frameDoc();
        const scroller = doc?.scrollingElement;
        if (!doc || !scroller || signal.aborted) return;
        const loaded = sectionList(doc);
        if (loaded.length === 0) return;
        const first = sectionSpine(loaded[0]);
        const last = sectionSpine(loaded[loaded.length - 1]);
        const screen = scroller.clientHeight;
        const below = scroller.scrollHeight - (scroller.scrollTop + screen);
        if (below < SCROLL_PRELOAD_SCREENS * screen && last < spine.length - 1) {
          const section = await buildSection(doc, last + 1, signal);
          if (signal.aborted) return;
          doc.body.append(section);
          observeSection(section);
          changed = true;
        } else if (scroller.scrollTop < SCROLL_PRELOAD_SCREENS * screen && first > 0) {
          const section = await buildSection(doc, first - 1, signal);
          if (signal.aborted) return;
          keepInPlace(doc, loaded[0], () => doc.body.insertBefore(section, loaded[0]));
          observeSection(section);
          changed = true;
        } else {
          if (trimSections(doc, scroller, screen)) changed = true;
          return;
        }
      }
    } catch (error) {
      if (!signal.aborted) toasts.show("error", "No se pudo mostrar el capítulo", errorMessage(error));
    } finally {
      windowBusy = false;
      // La ventana cambió: el capítulo y la posición visibles se recalculan una vez más.
      if (changed && !signal.aborted) scheduleScrollUpdate();
    }
  }

  /** Descarga los capítulos alejados de la vista. Devuelve si quitó alguno. */
  function trimSections(doc: Document, scroller: Element, screen: number): boolean {
    const keep = SCROLL_KEEP_SCREENS * screen;
    const loaded = sectionList(doc);
    const before = loaded.length;
    while (loaded.length > 1) {
      const section = loaded[0];
      if (section.offsetTop + section.offsetHeight >= scroller.scrollTop - keep) break;
      sectionObserver?.unobserve(section);
      keepInPlace(doc, loaded[1], () => section.remove());
      loaded.shift();
    }
    while (loaded.length > 1) {
      const section = loaded[loaded.length - 1];
      if (section.offsetTop <= scroller.scrollTop + screen + keep) break;
      sectionObserver?.unobserve(section);
      section.remove();
      loaded.pop();
    }
    return loaded.length !== before;
  }

  // ---------- Navegación ----------

  /** Modo continuo: desplaza la vista una fracción de pantalla (negativo, hacia arriba). */
  function scrollScreens(screens: number, smooth = true) {
    const scroller = frameDoc()?.scrollingElement;
    if (!scroller) return;
    scroller.scrollBy({ top: screens * scroller.clientHeight, behavior: smooth ? "smooth" : "instant" });
  }

  async function next() {
    if (loading) return;
    if (continuous) scrollScreens(0.9);
    else if (page < pages - 1) {
      page += 1;
      scrollToPage();
    } else if (chapter < spine.length - 1) {
      await loadChapter(chapter + 1);
    }
  }

  async function previous() {
    if (loading) return;
    if (continuous) scrollScreens(-0.9);
    else if (page > 0) {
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
    if (continuous) return jumpChapterScroll(1);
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
    if (continuous) return jumpChapterScroll(-1);
    const target = chapterStarts().findLast((s) => s.spine < chapter || (s.spine === chapter && s.page < page));
    if (target) await goToStart(target);
    else if (chapter > 0 || page > 0) await goToStart({ spine: 0, page: 0, fragment: null });
  }

  /**
   * Saltos de capítulo en modo continuo. Los capítulos cargados se comparan por
   * su posición en la tira; los no cargados están por encima o por debajo de
   * todos los cargados, según su documento.
   */
  async function jumpChapterScroll(direction: 1 | -1) {
    const doc = frameDoc();
    const scroller = doc?.scrollingElement;
    const loaded = doc ? sectionList(doc) : [];
    if (!doc || !scroller || loaded.length === 0) return;
    const first = sectionSpine(loaded[0]);
    const last = sectionSpine(loaded[loaded.length - 1]);
    const top = scroller.scrollTop;
    const starts = chapterStarts()
      .map((start) => ({ ...start, y: targetY(doc, start.spine, start) }))
      .sort((a, b) => a.spine - b.spine || (a.y ?? a.page) - (b.y ?? b.page));
    if (direction === 1) {
      const target = starts.find((s) => s.spine > last || (s.y !== null && s.y > top + 2));
      if (target) await scrollToTarget(target.spine, { fragment: target.fragment });
      else if (!scrollAtEnd) await scrollToTarget(spine.length - 1, { last: true });
    } else {
      const target = starts.findLast((s) => s.spine < first || (s.y !== null && s.y < top - 2));
      await scrollToTarget(target?.spine ?? 0, { fragment: target?.fragment });
    }
  }

  async function goToHref(href: string, fragment: string | null) {
    const index = spineIndex.get(href) ?? -1;
    if (index === -1) return;
    panel = null;
    if (continuous) await scrollToTarget(index, { fragment });
    else if (index === chapter && !loading) {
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
    doc.addEventListener("scroll", () => continuous && scheduleScrollUpdate(), { passive: true });
    doc.addEventListener(
      "load",
      (event) => {
        // Las imágenes cambian el tamaño del contenido: se repagina al cargarlas
        // o, en modo continuo, se mantiene la vista en el mismo punto del texto.
        // Otros elementos (como <style>) también emiten `load` y no deben hacerlo.
        const target = event.target;
        if (!(target instanceof Element) || (target.localName !== "img" && target.localName !== "image")) return;
        if (continuous) {
          restoreAnchor(doc);
          scheduleScrollUpdate();
        } else scheduleRelayout();
      },
      true,
    );
    doc.addEventListener(
      "wheel",
      (event) => {
        // En modo continuo la rueda desplaza el texto de forma nativa.
        if (continuous) return;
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
      if (continuous) toggleChrome();
      else if (x < 0.25) void previous();
      else if (x > 0.75) void next();
      else toggleChrome();
    });
  }

  // ---------- Barra de páginas ----------

  /** Pasos de la barra mientras no se conoce la paginación del libro (posición por tamaño). */
  const SLIDER_STEPS = 1000;
  /** Ancho de la vista previa sobre la barra, en px. */
  const PEEK_WIDTH = 240;
  /** Mínimo entre actualizaciones de la vista previa al mover el puntero. */
  const PEEK_INTERVAL_MS = 80;
  /** Diámetro del tirador de la barra (debe coincidir con el CSS). */
  const SLIDER_THUMB = 16;
  /** La vista previa oculta libera su capítulo pasado este tiempo. */
  const PEEK_RELEASE_MS = 3000;

  /** Punto del libro: documento, página en él (si se conoce la paginación) y fracción del documento. */
  type BookPoint = { spine: number; page: number | null; fraction: number };

  /** Con la paginación calculada la barra va por páginas; si no, por fracción del libro según el tamaño. */
  const sliderMax = $derived(offsets ? Math.max(0, offsets[offsets.length - 1] - 1) : SLIDER_STEPS);
  const sliderPosition = $derived.by(() => {
    if (offsets && globalPage !== null) return Math.min(sliderMax, globalPage - 1);
    const total = sizeOffsets[sizeOffsets.length - 1];
    if (!total) return 0;
    const size = sizeOffsets[chapter + 1] - sizeOffsets[chapter];
    return Math.round(((sizeOffsets[chapter] + position * size) / total) * SLIDER_STEPS);
  });
  /** Valor de la barra mientras se arrastra (aún no se ha navegado). */
  let dragValue = $state<number | null>(null);
  const sliderValue = $derived(dragValue ?? sliderPosition);
  let sliderHeld = false;

  /** Último índice con `values[i] <= target` (valores estrictamente crecientes). */
  function floorIndex(values: readonly number[], target: number): number {
    let low = 0;
    let high = values.length - 1;
    while (low < high) {
      const mid = Math.ceil((low + high) / 2);
      if (values[mid] <= target) low = mid;
      else high = mid - 1;
    }
    return low;
  }

  /** Punto del libro que corresponde a un valor de la barra. */
  function pointAt(value: number): BookPoint {
    const last = spine.length - 1;
    if (offsets && pagination) {
      const index = Math.min(last, floorIndex(offsets, value));
      const count = Math.max(pagination.chapters[index], 1);
      const at = Math.min(count - 1, Math.max(0, value - offsets[index]));
      return { spine: index, page: at, fraction: at / count };
    }
    const total = sizeOffsets[sizeOffsets.length - 1];
    const at = (value / SLIDER_STEPS) * total;
    const index = Math.min(last, floorIndex(sizeOffsets, at));
    const size = Math.max(sizeOffsets[index + 1] - sizeOffsets[index], 1);
    return { spine: index, page: null, fraction: Math.min(1, Math.max(0, (at - sizeOffsets[index]) / size)) };
  }

  async function goToPoint(point: BookPoint) {
    if (continuous) await scrollToTarget(point.spine, { position: point.fraction });
    else if (point.spine === chapter && !loading) {
      page = Math.min(pages - 1, point.page ?? Math.floor(point.fraction * pages));
      scrollToPage();
    } else await loadChapter(point.spine, { position: point.fraction });
  }

  // Al arrastrar solo se actualiza la vista previa; se navega al soltar (o con
  // cada pulsación de teclado), sin cargar los capítulos intermedios.
  function onSliderInput(event: Event) {
    dragValue = Number((event.currentTarget as HTMLInputElement).value);
  }

  async function onSliderChange(event: Event) {
    const value = Number((event.currentTarget as HTMLInputElement).value);
    dragValue = value;
    if (!overTrack) hidePeek();
    await goToPoint(pointAt(value));
    // Se mantiene el valor hasta llegar, para que el tirador no vuelva atrás un instante.
    if (dragValue === value) dragValue = null;
  }

  function endSliderDrag() {
    if (!sliderHeld) return;
    sliderHeld = false;
    if (!overTrack) hidePeek();
  }

  // ---------- Vista previa sobre la barra ----------
  //
  // Es una página real del libro en miniatura: un iframe con el tamaño y el
  // estilo del lector, reducido con `scale`. Solo carga capítulo al cambiar de
  // capítulo; dentro del mismo, basta con desplazar la página.

  let track: HTMLDivElement | undefined = $state();
  let peekFrame: HTMLIFrameElement | undefined = $state();
  /** Valor de la barra bajo el puntero y posición horizontal del tirador, en px. */
  let peek = $state<{ value: number; x: number } | null>(null);
  let overTrack = false;
  let peekTimer: ReturnType<typeof setTimeout> | undefined;
  let releaseTimer: ReturnType<typeof setTimeout> | undefined;
  let lastPeekCommit = 0;
  /** Documento cargado en la vista previa (−1: ninguno). */
  let peekSpine = -1;
  let peekRequest: AbortController | undefined;

  const peekScale = $derived(frameWidth > 0 ? PEEK_WIDTH / frameWidth : 0);
  const peekLabel = $derived.by(() => {
    if (!peek) return { place: "", title: "" };
    const point = pointAt(peek.value);
    return {
      place: point.page !== null ? `Página ${peek.value + 1}` : `${Math.round((peek.value / SLIDER_STEPS) * 100)} %`,
      title: toc[findSection(point.spine, point.page ?? 0)]?.title ?? "",
    };
  });

  function onTrackMove(event: PointerEvent) {
    if (!track || spine.length === 0 || !ready) return;
    const rect = track.getBoundingClientRect();
    const usable = Math.max(1, rect.width - SLIDER_THUMB);
    const raw = Math.min(1, Math.max(0, (event.clientX - rect.left - SLIDER_THUMB / 2) / usable));
    const value = Math.round(raw * sliderMax);
    const changed = peek?.value !== value;
    peek = { value, x: SLIDER_THUMB / 2 + raw * usable };
    clearTimeout(releaseTimer);
    if (!changed) return;
    clearTimeout(peekTimer);
    peekTimer = setTimeout(() => void renderPeek(), Math.max(0, lastPeekCommit + PEEK_INTERVAL_MS - performance.now()));
  }

  async function renderPeek() {
    lastPeekCommit = performance.now();
    if (!peek || !peekFrame) return;
    const point = pointAt(peek.value);
    let doc = peekFrame.contentDocument;
    if (point.spine !== peekSpine) {
      peekRequest?.abort();
      peekRequest = new AbortController();
      const { signal } = peekRequest;
      try {
        await frameReady(() => peekFrame, signal);
        doc = peekFrame?.contentDocument ?? null;
        if (!doc || signal.aborted) return;
        await renderChapter(doc, spine[point.spine], signal);
        await settle(doc, signal);
      } catch {
        return;
      }
      if (signal.aborted) return;
      peekSpine = point.spine;
      // El puntero pudo pasar a otro capítulo mientras este cargaba.
      if (peek && pointAt(peek.value).spine !== peekSpine) return void renderPeek();
    } else if (doc) applyStyle(doc, false);
    if (!doc || !peek) return;
    const latest = pointAt(peek.value);
    const count = countPages(doc);
    const target = Math.min(count - 1, latest.page ?? Math.floor(latest.fraction * count));
    const scroller = doc.scrollingElement;
    if (scroller) scroller.scrollLeft = target * (doc.defaultView?.innerWidth ?? 1);
  }

  function hidePeek() {
    clearTimeout(peekTimer);
    peekRequest?.abort();
    peek = null;
    clearTimeout(releaseTimer);
    releaseTimer = setTimeout(() => {
      peekFrame?.contentDocument?.body?.replaceChildren();
      peekSpine = -1;
    }, PEEK_RELEASE_MS);
  }

  function onTrackLeave() {
    overTrack = false;
    if (!sliderHeld) hidePeek();
  }

  $effect(() => () => {
    clearTimeout(peekTimer);
    clearTimeout(releaseTimer);
    peekRequest?.abort();
  });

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
    // Las flechas sobre la barra de páginas las gestiona la propia barra.
    if (event.target instanceof HTMLInputElement) return;
    const key = event.key;
    if (event.ctrlKey && key.toLowerCase() === "d") void toggleBookmark();
    else if (event.ctrlKey && key === "ArrowRight") void nextChapter();
    else if (event.ctrlKey && key === "ArrowLeft") void previousChapter();
    else if (continuous && key === "ArrowDown") scrollScreens(SCROLL_LINE_PX / Math.max(frameHeight, 1), false);
    else if (continuous && key === "ArrowUp") scrollScreens(-SCROLL_LINE_PX / Math.max(frameHeight, 1), false);
    else if (key === "ArrowRight" || key === "PageDown" || (key === " " && !event.shiftKey)) void next();
    else if (key === "ArrowLeft" || key === "PageUp" || (key === " " && event.shiftKey)) void previous();
    else if (key === "Home") void (continuous ? scrollToTarget(0) : loadChapter(0));
    else if (key === "End")
      void (continuous
        ? scrollToTarget(spine.length - 1, { last: true })
        : loadChapter(spine.length - 1, { last: true }));
    else if (key === "F11") void toggleFullscreen();
    else if (key === "Escape") {
      if (panel) panel = null;
      else void (nav.fullscreen ? toggleFullscreen() : back());
    } else return;
    event.preventDefault();
  }

  // ---------- Marcadores ----------

  const here = $derived({ type: "epub" as const, spine: chapter, position });
  const marked = $derived(ready && bookmarks.find(here) !== undefined);

  async function toggleBookmark() {
    if (!ready) return;
    const place = currentToc?.title ?? `Capítulo ${chapter + 1}`;
    await bookmarks.toggle(here, percent, `${place} · página ${chapterPage + 1}`);
  }

  async function jumpTo(bookmark: Bookmark) {
    if (bookmark.locator.type !== "epub") return;
    panel = null;
    const { spine: target, position: at } = bookmark.locator;
    if (continuous) await scrollToTarget(target, { position: at });
    else if (target === chapter && !loading) {
      page = Math.min(pages - 1, Math.floor(at * pages + 1e-6));
      scrollToPage();
    } else {
      await loadChapter(target, { position: at });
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

<svelte:window onkeydown={onKeydown} onpointerup={endSliderDrag} onpointercancel={endSliderDrag} />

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

      <div class="row" role="radiogroup" aria-label="Disposición">
        <span>Disposición</span>
        <div class="segmented">
          {#each LAYOUT_OPTIONS as option (option.value)}
            <button
              role="radio"
              aria-checked={style.layout === option.value}
              class:selected={style.layout === option.value}
              title={option.value === "double"
                ? "Por páginas: dos cuando la ventana es lo bastante ancha"
                : "Desplazamiento continuo hacia abajo por todo el libro"}
              onclick={() => epubStyle.update({ layout: option.value })}>{option.label}</button
            >
          {/each}
        </div>
      </div>
    </div>
  {/if}

  <div class="body">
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
      disabled={atStart}
      aria-label="Capítulo anterior"
      title="Inicio del capítulo o capítulo anterior (Ctrl+←)"
    >
      <span class="icon double" aria-hidden="true">&#xE76B;&#xE76B;</span>
    </button>
    <button
      class="tool"
      onclick={previous}
      aria-label={continuous ? "Pantalla anterior" : "Página anterior"}
      title={continuous ? "Subir una pantalla (←)" : "Página anterior (←)"}
    >
      <span class="icon" aria-hidden="true">&#xE76B;</span>
    </button>
    <div
      class="track"
      bind:this={track}
      role="presentation"
      onpointerenter={() => (overTrack = true)}
      onpointermove={onTrackMove}
      onpointerleave={onTrackLeave}
    >
      <input
        type="range"
        min="0"
        max={sliderMax}
        value={sliderValue}
        disabled={!ready}
        onpointerdown={() => (sliderHeld = true)}
        oninput={onSliderInput}
        onchange={onSliderChange}
        aria-label="Posición en el libro"
        aria-valuetext={offsets ? `Página ${sliderValue + 1} de ${sliderMax + 1}` : percentLabel}
        style:--progress="{sliderMax > 0 ? (sliderValue / sliderMax) * 100 : 100}%"
      />
      <!-- Siempre montada (oculta) para no recrear el iframe en cada pasada del puntero. -->
      <div class="peek" class:visible={peek !== null} style:left="{peek?.x ?? 0}px" aria-hidden="true">
        <div class="peek-view" style:width="{PEEK_WIDTH}px" style:height="{frameHeight * peekScale}px">
          <iframe
            bind:this={peekFrame}
            title="Vista previa"
            tabindex="-1"
            sandbox="allow-same-origin"
            style:width="{frameWidth}px"
            style:height="{frameHeight}px"
            style:transform="scale({peekScale})"
            {srcdoc}
          ></iframe>
        </div>
        <span class="peek-label" style:max-width="{PEEK_WIDTH}px">
          <strong>{peekLabel.place}</strong>{#if peekLabel.title}&nbsp;· {peekLabel.title}{/if}
        </span>
      </div>
    </div>
    <button
      class="tool"
      onclick={next}
      aria-label={continuous ? "Pantalla siguiente" : "Página siguiente"}
      title={continuous ? "Bajar una pantalla (→)" : "Página siguiente (→)"}
    >
      <span class="icon" aria-hidden="true">&#xE76C;</span>
    </button>
    <button
      class="tool"
      onclick={nextChapter}
      disabled={atEnd}
      aria-label="Capítulo siguiente"
      title="Capítulo siguiente (Ctrl+→)"
    >
      <span class="icon double" aria-hidden="true">&#xE76C;&#xE76C;</span>
    </button>
    {#if continuous}
      <span
        class="counter"
        title="En modo continuo, la página es la equivalente con la disposición de una página"
      >
        {#if globalPage !== null && totalPages !== null}{globalPage}/{totalPages} ·{/if}
        {percentLabel}
      </span>
    {:else if globalPage !== null && totalPages !== null}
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

  .track {
    position: relative;
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    /* Zona de puntería más alta que los 4 px de la barra. */
    align-self: stretch;
    min-height: 24px;
  }

  .track input[type="range"] {
    flex: 1;
    height: 4px;
    appearance: none;
    border-radius: 2px;
    background: linear-gradient(90deg, var(--accent) var(--progress), var(--chrome-line) var(--progress));
    outline-offset: 6px;
  }

  .track input[type="range"]::-webkit-slider-thumb {
    appearance: none;
    width: 16px;
    height: 16px;
    border-radius: 50%;
    background: var(--page-bg);
    border: 4px solid var(--accent);
  }

  .track input[type="range"]:disabled {
    opacity: 0.5;
  }

  .peek {
    position: absolute;
    bottom: calc(100% + 10px);
    z-index: 5;
    transform: translateX(-50%);
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 4px;
    padding: 4px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--chrome-line);
    background: var(--chrome-bg);
    box-shadow: 0 6px 20px rgba(0, 0, 0, 0.25);
    pointer-events: none;
    visibility: hidden;
  }

  .peek.visible {
    visibility: visible;
  }

  .peek-view {
    overflow: hidden;
    background: var(--page-bg);
  }

  .peek-view iframe {
    transform-origin: 0 0;
    pointer-events: none;
  }

  .peek-label {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: 12px;
    font-variant-numeric: tabular-nums;
    color: var(--chrome-muted);
  }

  .peek-label strong {
    color: var(--page-fg);
    font-weight: 600;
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

  /* Página e índice lateral (opcional) a la derecha, junto a los botones de la
     barra: el índice no tapa el texto. */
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
    border-left: 1px solid var(--chrome-line);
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
