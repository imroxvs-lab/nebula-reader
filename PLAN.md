# Nebula Reader — Plan de desarrollo

Lector de libros y cómics electrónicos para Windows 11, en Rust + Tauri 2.
Objetivo: diseño moderno (estilo Windows 11, Mica), bajo consumo de RAM y recursos.

Objetivos de recursos (medidos en release con `scripts/measure.ps1`, suma de la app y de sus procesos WebView2; resultados en [Métricas](#métricas-de-rendimiento)):
- **Métrica principal: working set privado** (columna «Memoria» del Administrador de tareas). El *commit* es secundario: en el proceso GPU incluye reservas de Direct3D que no ocupan RAM física.
- Reposo: no superar en más de ~30 MB la línea base de v0.1.0. Un objetivo absoluto (< 120 MB) no es realista: WebView2 solo ya consume ~147 MB de memoria privada con una página vacía.
- Lectura: crecimiento acotado y estable al pasar páginas (sin fugas).
- Instalador NSIS: < 10 MB.

## Cómo usar este plan
Flujo de trabajo **por fases**:
1. El asistente implementa todas las tareas pendientes de la fase.
2. Cada tarea se marca `[x]` cuando está implementada y verificada por el asistente:
   - `cargo fmt --all`, `cargo clippy --all-targets --all-features -- -D warnings`,
     `cargo test --workspace`, `npm run check` y `npm run build` en verde;
   - si afecta a la interfaz: compilación release, apertura de la app, capturas y medición con
     `scripts/measure.ps1`.
3. Al terminar la fase, el asistente avisa con un informe: cambios, checks ejecutados, lo no
   verificado y los pasos exactos para que el usuario lo pruebe.
4. El usuario revisa la fase completa y pide cambios si hace falta. Si una tarea marcada no le
   convence, vuelve a `[ ]` con una nota de lo que hay que corregir.
5. La fase se marca ✅ y se crea su tag **solo** cuando el usuario la aprueba; entonces se pasa a la siguiente.
6. Al aprobar una fase se sube la versión (`Cargo.toml`, `tauri.conf.json`, `package.json`) y se publica en GitHub (`github.com/imroxvs-lab/nebula-reader`): `git push origin main` y `git push origin <tag>`.
   Solo se publican archivos del programa; los del asistente se excluyen localmente en `.git/info/exclude`.
- Compilar/ejecutar la app con herramientas de **Windows** (`cargo.exe`, `npm`); `nebula-core` también se puede testear desde WSL.

## Arquitectura (decisiones fijas)
- Workspace Cargo: `crates/nebula-core` (lib sin Tauri: dominio, formatos, SQLite) + `src-tauri` (bin fino).
- Frontend: Svelte 5 + TypeScript + Vite con **SvelteKit 3** en modo SPA (`adapter-static` 4, `ssr = false`). En SvelteKit 3 no existe `svelte.config.js`: la configuración se pasa a `sveltekit({...})` en `vite.config.js`, y `tsconfig.json` extiende `$app/tsconfig`. Tampoco existe el alias `$lib`: se usa `#lib` (`imports` de `package.json`) y los módulos `.ts` se importan con extensión (`#lib/api.ts`).
- Bytes de páginas y recursos servidos por el protocolo `nebula://` (nunca base64 por IPC).
- Despacho por enum (`OpenDocument`, `ArchiveBackend`), no `dyn`.
- SQLite con `rusqlite` (`bundled`) y migraciones numeradas vía `PRAGMA user_version`.
- Errores: `thiserror` en core, `CommandError` serializable en Tauri. `tracing` para logs. `#![forbid(unsafe_code)]` en core.
- Seguridad: capabilities mínimas, CSP estricta, toda la E/S en Rust.

## Herramientas de desarrollo
- `cargo run --release -p nebula-core --example make_comic -- <salida.cbz|.cb7|carpeta> [páginas] [ancho] [alto]`: cómics de prueba con páginas numeradas (también apaisadas).
- `cargo run -p nebula-core --example make_epub -- <carpeta>`: un EPUB 3 de prueba (con contenido hostil) y un EPUB 2.
- `cargo run -p nebula-core --example make_pdf -- <salida.pdf> [páginas]`: PDF de prueba.
- `cargo run -p nebula-core --example import -- <db> <rutas>`: importación sin interfaz.
- `cargo run --release -p nebula-core --example bench`: portadas y lectura por formato.
- `cargo run --release -p nebula-core --features pdf --example bench_library -- <pdfium.dll> <archivo.pdf>` mide la apertura de CBZ y EPUB, los filtros con 20 000 libros y la portada PDF. Sin argumentos omite la portada.
- `cargo run --release -p nebula-core --example bench_pages -- <cómic> [páginas]`: lectura seguida de un cómic y salto a la mitad (CBZ, CBR y CB7, sólidos o no).
- `node --test scripts/pagination.test.mjs` comprueba la paginación de los EPUB guardada entre sesiones.
- `node --test scripts/toc.test.mjs` comprueba la selección de la sección activa en índices con destinos repetidos o desordenados.
- `cargo run --release -p nebula-core --features pdf --example bench_pdf -- <pdfium.dll> <archivo.pdf> [ancho] [páginas…]`: apertura, render, JPEG, vista previa y texto por página.
- Tests de PDF con PDFium real: `set NEBULA_PDFIUM=src-tauri\resources\pdfium\pdfium.dll` (si no se define, se omiten).
- `scripts/fetch-pdfium.ps1` descarga `pdfium.dll` (versión y SHA-256 fijados). **Hay que ejecutarlo antes de compilar.**

---

## Publicación en GitHub ✅
- [x] Repositorio público `github.com/imroxvs-lab/nebula-reader` con `main`, tags y licencia MIT
- [x] Historial sin archivos del asistente (se reescribió antes del primer push: los hashes anteriores ya no son válidos)
- [x] Sin coautoría del asistente: verificado por el usuario en GitHub

---

## Fase 1 — Base, pantalla de inicio y SQLite (v0.1.0) ✅

### Tareas
- [x] 1.1 Scaffold con `create-tauri-app` (SvelteKit 3 + TS) desde Windows; convertir a workspace; crear `crates/nebula-core`; lints, `[profile.release]` (lto, codegen-units=1, opt-level="s", strip, panic=abort), `.gitignore`, `git init`
- [x] 1.2 Dominio y errores: `BookId`, `BookFormat` (detección por extensión), `BookKind`, `Book`, `NewBook`, `SortBy`, `LibraryQuery`, `ImportReport`, `CoreError` + tests
- [x] 1.3 SQLite: `Library` (open / open_in_memory), migración 1 (`books`, `settings`, WAL, foreign_keys), CRUD, búsqueda/filtro/orden, settings + tests
- [x] 1.4 Importación de archivos/carpetas (`walkdir`), filtro de formatos, duplicados, título desde nombre de archivo, `ImportReport` + tests
- [x] 1.5 Capa Tauri: `AppState`, comandos `library_list/import/remove`, `settings_get/set`, `CommandError`, BD en AppData, capabilities y CSP, plugins dialog y window-state
- [x] 1.6 Shell UI: TitleBar propia, Mica, Sidebar, tema claro/oscuro/sistema persistido
- [x] 1.7 Pantalla de inicio y biblioteca: HomeView (recientes, estado vacío), LibraryView (búsqueda, orden, filtro), BookCard con portada provisional
- [x] 1.8 Importación desde UI (diálogo de archivos/carpeta, drag&drop), toasts, quitar libro

### Validación
- [x] Checks automáticos en verde
- [x] Importar archivos mixtos y carpeta; los no soportados se informan
- [x] Cerrar y reabrir: biblioteca, tema y ventana persisten
- [x] Duplicados ignorados; búsqueda/orden/filtro correctos
- [x] Línea base medida en release (RAM en reposo, tiempo de arranque) y anotada abajo
- [x] Tag `v0.1.0`

## Fase 2 — Lector CBZ, portadas y progreso (v0.2.0) ✅

### Tareas
- [x] 2.1 `ComicArchive` con backend zip, orden natural, filtro de imágenes, límites anti zip-bomb + tests (proptest)
- [x] 2.2 Miniaturas: portada desde la primera página, redimensionado con `image`, caché en `AppData/thumbs`
- [x] 2.3 Migración 2: `page_count`, `cover_status` (en lugar de `cover_path`, ver registro), tabla `progress`
- [x] 2.4 Protocolo `nebula://` (páginas y miniaturas), comandos `book_open`, `progress_save`, LRU de documentos
- [x] 2.5 UI: portadas reales lazy, `ComicReader` (encaje, zoom, teclado/rueda, precarga ±2), barra de progreso
- [x] 2.6 "Continuar leyendo" en inicio y `last_opened_at`

### Validación
- [x] Checks automáticos en verde
- [x] Cómic de 200+ páginas fluido; progreso se restaura al reabrir
- [x] Zip corrupto y rutas `..` manejados sin fallo
- [x] RAM en lectura medida y anotada
- [x] Tag `v0.2.0`

## Fase 3 — EPUB (v0.3.0) ✅

### Tareas
- [x] 3.1 Parser EPUB (container.xml → OPF → spine, TOC nav/NCX, metadatos, portada) con normalización segura de rutas + tests
- [x] 3.2 Migración 3: `author`, `series`, `series_index`; importación con metadatos reales (EPUB y `ComicInfo.xml` de CBZ)
- [x] 3.3 Recursos EPUB por `nebula://` con CSP que bloquea scripts
- [x] 3.4 `EpubReader`: iframe sandbox, paginación CSS columns, TOC, progreso
- [x] 3.5 Ajustes tipográficos: fuente, tamaño, interlineado, márgenes, tema papel/sepia/oscuro

### Validación
- [x] Checks automáticos en verde
- [x] EPUB 2 y EPUB 3 correctos; EPUB malformado da un error amigable
- [x] `<script>` dentro de un EPUB no se ejecuta
- [x] Tag `v0.3.0`

## Fase 4 — PDF (v0.4.0) ✅

### Tareas
- [x] 4.1 `pdf.rs` con `pdfium-render` tras feature `pdf`; render bajo demanda a la anchura visible
- [x] 4.2 Empaquetar `pdfium.dll`; si falta, PDF se deshabilita con mensaje claro
- [x] 4.3 `PdfReader` reutilizando los controles del lector de cómics; zoom con re-render; portada desde la página 1

### Validación
- [x] Checks automáticos en verde
- [x] PDF de 500+ páginas con RAM estable al pasar páginas
- [x] Tag `v0.4.0`

## Fase 5 — CBR, CB7 y modos de cómic avanzados (v0.5.0) ✅

### Tareas
- [x] 5.1 Backends `unrar` y `sevenz-rust2` en `ArchiveBackend`, índice al abrir y caché de páginas
- [x] 5.2 Doble página
- [x] 5.3 Lectura RTL (manga)
- [x] 5.4 Scroll vertical continuo (webtoon) y opciones por libro

### Validación
- [x] Checks automáticos en verde
- [x] CBR/CB7 reales; archivos protegidos o corruptos dan un error amigable
- [x] Tag `v0.5.0`

## Fase 6 — Organización y ajustes (v0.6.0) ✅

### Tareas
- [x] 6.1 Migración: `bookmarks`, `collections`, `collection_books`, estado leído/pendiente
- [x] 6.2 Pantalla de Ajustes (tema, acento, comportamiento del lector, carpetas de la biblioteca con revisión manual o al iniciar)
- [x] 6.3 Marcadores y colecciones/estanterías en la UI
- [x] 6.4 Filtros por estado/autor/serie; reescaneo y detección de archivos movidos/eliminados
- [x] 6.5 Accesibilidad: navegación por teclado, foco visible, contraste

### Validación
- [x] Checks automáticos en verde
- [x] Migraciones aplicadas sobre una BD de v0.5.0 sin pérdida de datos
- [x] Tag `v0.6.0`

## Fase 7 — Distribución y rendimiento (v1.0.0) ✅

### Tareas
- [x] 7.1 Instalador NSIS e icono
- [x] 7.2 Asociaciones de archivo (.cbz/.cbr/.cb7/.epub; .pdf solo en «Abrir con»), apertura por argumento, `single-instance`
- [x] 7.3 `THIRD_PARTY_LICENSES` (unrar, pdfium, etc.)
- [x] 7.4 Medición en release y ajuste (opt-level, tamaños de LRU, resolución de render, virtualización del grid si hace falta)
- [ ] 7.5 (Opcional) Actualizaciones automáticas con `tauri-plugin-updater` — **no implementada**: requiere claves de firma y publicar los instaladores en GitHub Releases; pendiente de decisión del usuario

### Validación
- [x] Instalación limpia en Windows 11; doble clic en un archivo asociado lo abre en la instancia existente
- [x] Métricas finales comparadas con la línea base
- [x] Tag `v1.0.0`

## Fase 8 — Navegación instantánea en PDF y selección de texto (v1.1.0) ✅

Problema: en un PDF largo, saltar de la página 1 a la 300 (barra de páginas, Fin, marcador) se queda cargando antes de mostrarla.
Objetivo: que el salto se perciba como instantáneo y poder seleccionar el texto de los PDF.

### Diagnóstico (medido el 2026-12-03, release, PDF reales de 757 y 724 páginas, ancho 1536 px)
| Paso por página | Tiempo |
|---|---|
| Reabrir el archivo (`load_pdf_from_file`) | 1–5 ms (no es el problema) |
| Render PDFium | 10–90 ms (según página y caché del disco) |
| `as_image().to_rgb8()` | ~5 ms |
| **JPEG con `image` (q90)** | **70–120 ms**, 250–670 KB |
| JPEG con `jpeg-encoder` 0.7 (`simd`, q85) | 34–40 ms |
| Vista previa a 384 px (render + JPEG) | 12–30 ms (el render de PDFium apenas baja con la resolución) |

Causas:
1. **La codificación JPEG es el 60–80 % del coste** de cada página.
2. **La barra de páginas navega en cada `oninput`**: arrastrar de 1 a 300 cambia `index` decenas de veces. Cada valor pide su página y 3 precargas, nadie cancela esas peticiones en Rust y PDFium está serializado (feature `thread_safe`). La página final espera detrás de toda la cola.
3. **Sin prioridades**: incluso en un salto único (Fin, marcador), la página visible compite por PDFium con sus 3 precargas.
4. **Nada que mostrar mientras tanto**: se ve el spinner hasta tener la página a resolución completa.

### Tareas
- [x] 8.1 Medición reproducible: ejemplo `bench_pdf` (render, JPEG, vista previa y texto por página) y tiempos de cada página en `serve_pdf` con `tracing` a nivel `debug`
- [x] 8.2 Codificador rápido: `jpeg-encoder` (con `simd`) sobre los bytes BGRA del bitmap de PDFium, calidad 85
- [x] 8.3 Barra de páginas sin avalancha: al arrastrar solo se piden vistas previas; la página nítida llega al soltar o tras 150 ms sin movimiento
- [x] 8.4 Cola de PDFium con prioridad en un hilo propio, con descarte de las peticiones obsoletas; el JPEG se codifica fuera de la cola, en paralelo
- [x] 8.5 Vista previa progresiva (384 px) mientras llega la página nítida, en saltos y al arrastrar la barra
- [x] 8.6 Caché de páginas renderizadas: **no hace falta**, WebView2 ya reutiliza las páginas recientes (ver registro)
- [x] 8.7 Selección de texto: capa de texto transparente sobre cada página PDF (comando `pdf_page_text`), para seleccionar y copiar

### Validación
- [x] Checks automáticos en verde (incluidos los tests de PDF con PDFium real)
- [x] Salto a una página lejana (Fin, Inicio, barra): vista previa en < 50 ms y página nítida en < 150 ms, medido en el servidor con el PDF real de 757 páginas
- [x] Arrastrar la barra de la página 0 a la 304: solo vistas previas durante el arrastre, sin cola al soltar
- [x] Selección de texto alineada con la página y copia al portapapeles (acentos incluidos)
- [ ] RAM en lectura con `scripts/measure.ps1` (no medida: ver registro)
- [x] Revisión del usuario: fluidez, nitidez con calidad 85 y selección de texto
- [x] Tag `v1.1.0`

## Fase 9 — Índice en PDF y números de página en el índice EPUB (v1.2.0) ✅

Problema: los PDF no muestran índice aunque el archivo traiga marcadores (*outline*), y el índice de los EPUB solo lista las secciones, sin la página en la que empieza cada una.
Objetivo: un índice navegable en los PDF y el número de página junto a cada sección en ambos formatos.

### Tareas
- [x] 9.1 Núcleo: `PdfEngine::outline` lee los marcadores con PDFium (destino `/Dest` o acción `GoTo`) y los aplana con su nivel; con límites frente a PDF dañados u hostiles
- [x] 9.2 App: `book_open` devuelve el índice del PDF en `ReaderContent::Pdf { outline }`
- [x] 9.3 Interfaz: panel de índice compartido (`TocPanel.svelte`) con el número de página a la derecha y la sección actual resaltada; botón «Índice» en el lector de PDF
- [x] 9.4 EPUB: paginación del libro entero en segundo plano (iframe oculto con el mismo tamaño y estilo) para mostrar la página de cada sección; el pie pasa a «página X de N» del libro
- [x] 9.5 EPUB: botones de doble flecha en el pie (y Ctrl+← / Ctrl+→) para saltar al capítulo anterior o siguiente
- [x] 9.6 Índice plegable (EPUB y PDF): las entradas con subsecciones se contraen y expanden; «Expandir todo» y «Contraer todo»
- [x] 9.7 Índice como panel lateral fijo (EPUB y PDF): no tapa el documento y sigue abierto hasta volver a pulsar su botón; un clic navega y el doble clic despliega o agrupa
- [x] 9.8 Corrección: las opciones del desplegable «Fuente» (panel Aspecto del EPUB) eran negras sobre fondo oscuro
- [x] 9.9 Optimización: una sola apertura del PDF al abrirlo (`PdfEngine::summary`); en EPUB, búsquedas por mapa en vez de lineales, progreso con sumas acumuladas y liberación del iframe de medición al terminar

### Validación
- [x] Checks automáticos en verde (incluidos los tests de PDF con PDFium real)
- [x] PDF real con marcadores: índice anidado, números correctos y salto a la página al pulsar
- [x] PDF sin marcadores: botón «Índice» desactivado
- [x] EPUB real: números de página del índice coinciden con la página que muestra el pie al saltar
- [x] EPUB: al cambiar tamaño de letra, márgenes o el tamaño de la ventana, los números se recalculan
- [x] Libro EPUB grande: el cálculo no entorpece la lectura (tiempo hasta tener números)
- [x] EPUB: las dobles flechas saltan entre capítulos (entradas de primer nivel del índice, no subsecciones) y, en un libro sin índice, entre documentos
- [x] Índice: al abrirlo solo está desplegada la rama de la sección actual; plegar, desplegar, «Expandir todo» y «Contraer todo» funcionan
- [x] Índice lateral: no tapa la página, sigue abierto al navegar, solo lo cierra su botón y cada documento empieza con él cerrado; un clic en una sección navega y el doble clic la despliega o la agrupa
- [x] Desplegable «Fuente» legible en los temas Papel, Sepia y Oscuro
- [x] Revisión del usuario
- [x] Tag `v1.2.0`

## Fase 10 — Disposiciones del EPUB e índice a la derecha (v1.3.0) ✅

Objetivo: elegir en el EPUB entre lectura por páginas y desplazamiento continuo por todo el libro, y llevar el índice lateral a la derecha, junto a los botones de la barra.

### Tareas
- [x] 10.1 Índice lateral a la derecha en EPUB y PDF
- [x] 10.2 Disposición del EPUB en el panel «Aspecto» (`epubStyle.layout`): «Dos páginas» (el comportamiento de siempre, por defecto: dos columnas desde 1000 px y una en ventanas estrechas) y «Continuo». Hubo también una opción «Una página» (centrada, con ancho máximo); el usuario la descartó al probarla
- [x] 10.3 Modo continuo: todo el libro como una tira que se desplaza hacia abajo, cargando y descargando capítulos alrededor de la vista
- [x] 10.4 Modo continuo: índice con las páginas paginadas con una columna, sección actual según la posición real de los títulos, saltos de capítulo, marcadores, Inicio/Fin y progreso guardado
- [x] 10.5 Barra de páginas del EPUB desplazable, como la del PDF, con vista previa de la página bajo el puntero (miniatura real y sección)

### Validación
- [x] Checks automáticos en verde
- [x] Prueba automatizada en la app (EPUB real de 20 documentos con imágenes, caché vacía): 400 desplazamientos sin saltos de la vista; saltos del índice que dejan el título arriba; saltos de capítulo, Inicio/Fin y cambio de disposición sin perder la posición
- [x] Barra de páginas: vista previa con el texto de la página señalada; al soltar, salto a la página exacta en modo paginado y continuo
- [x] Revisión del usuario
- [x] Tag `v1.3.0`

---

## Métricas de rendimiento
| Versión | RAM reposo | RAM lectura | Arranque | Tamaño instalador |
|---------|-----------|-------------|----------|-------------------|
| v0.1.0 | **82 MB** privateWS vacía / **86 MB** con 21 elementos (*commit* 170 / 252 MB) | — | ~85–130 ms hasta ventana visible | 1,80 MiB |
| v0.2.0 | **94 MB** con 23 elementos (*commit* 280 MB) | **110–115 MB** leyendo un CBZ de 220 páginas de 1600×2400 (1,3 MB/página); estable tras pasar 45 páginas y volver | ~100–120 ms | 2,06 MiB |
| v0.3.0 | **94–96 MB** con 25 elementos | **105–116 MB** leyendo un EPUB; estable tras pasar 80 páginas (CPU en reposo ≈ 0) | ~75–250 ms | 2,12 MiB |
| v0.4.0 | **94–99 MB** con 27 elementos | **107–112 MB** leyendo un PDF de 500 páginas; estable tras recorrer las 500 y con zoom | ~75–320 ms | 5,05 MiB (incluye `pdfium.dll`, 7,8 MB sin comprimir) |
| v0.5.0 | **103–105 MB** con 31 elementos y portadas reales | **113–129 MB** (CBR sólido en doble página, webtoon de 40 páginas, CBR real de 83 páginas) | ~270–290 ms | 5,24 MiB |
| v0.6.0 | **103–108 MB** con 34 elementos | **≈136 MB** máximo tras abrir un CBR en doble página y un EPUB en la misma sesión | ~80–290 ms | 5,28 MiB |
| v1.0.0 | **106–107 MB** con 34 elementos; **112 MB** con 2034 elementos (antes de virtualizar: 209 MB) | 105–136 MB según formato | ~85–290 ms | 5,34 MiB (ejecutable 6,6 MB) |

### Optimizaciones posteriores a v1.2.0 · 20/12/2026

Prueba en release a 1200 × 800, con biblioteca aislada y documentos generados. RAM privada de la aplicación y sus seis procesos WebView2. Con un arranque independiente por caso, sin depurador, la biblioteca vacía ocupó 85,8 MiB. Medianas de 13 muestras por caso con tres títulos en la biblioteca, desde el segundo 2 hasta el 8.

| Vista | RAM en reposo | Avances | Mediana | P95 |
|---|---:|---:|---:|---:|
| Inicio | 91,3 MiB | — | — | — |
| PDF de texto, 750 páginas | 94,2 MiB | 45 | 12 ms | 12 ms |
| CBZ, 90 imágenes de 1600 × 2400 | 93,0 MiB | 55 | 24 ms | 35 ms |
| EPUB, 120 capítulos y notas | 162,1 MiB | 50 | 10 ms | 13 ms |

En una sesión continua con diagnóstico de WebView2, se midió desde la orden de avance hasta el siguiente fotograma con el contenido listo, incluida la decodificación de la imagen nítida. El salto más lento entre los extremos del PDF tardó 59 ms. El máximo de RAM observado cada 0,5 s fue de 222,3 MiB en desplazamiento vertical del CBZ. Tras repetir aperturas y volver a Inicio quedaron 158,2 MiB a los 14 s. La prueba corta no permite descartar fugas a largo plazo.

### Optimizaciones de v1.3.1 · 22/12/2026

Release a 1200 × 800, con bibliotecas aisladas y documentos generados. «App» es el proceso principal y «total», la app con sus procesos WebView2 (con la depuración remota activa, igual en las dos versiones). Una o dos ejecuciones por caso.

| Caso | v1.3.0 | v1.3.1 |
|---|---:|---:|
| CB7 sólido (120 páginas, 158 MB): primera página | 6,3 s | 0,5 s |
| CB7 sólido: CPU de la app al leer 10 páginas | 19,2 s | 1,7 s |
| CB7 sólido: RAM total | 394 MB | 119 MB |
| CBR sólido: CPU de la app al pasar 25 páginas seguidas | 6,2 s | 3,5 s |
| CBR sólido: espera máxima al pasar página | 329 ms | 63 ms |
| CBR sólido: RAM total | 111 MB | 148 MB (ver el registro) |
| EPUB de 1291 páginas ya abierto antes: total de páginas en el pie | 1254 ms | 8 ms |
| EPUB de 1291 páginas ya abierto antes: RAM total | 187 MB | 93 MB |
| Importar 800 archivos recién copiados (EPUB y CBZ) | 7,1 s | 1,8 s |
| JPEG de una página de PDF a 1536 px | ≈40 ms | ≈24 ms |
| Portada de una página de 1600 × 2400 | ≈45 ms | ≈34 ms |
| Ejecutable | 6,85 MB | 6,96 MB |

El arranque (≈430 ms hasta la interfaz), la RAM en reposo (≈90 MB) y el paso de páginas en CBZ y PDF no cambian de forma apreciable.

## Registro de cambios del plan
- Fase 1:
  - **SvelteKit 3.4** en vez de 2.x por decisión del usuario: 2.x tenía vulnerabilidades (`@sveltejs/kit`, `cookie`) según `npm audit`; ahora da 0.
  - **MSRV**: 1.89 por `rusqlite` 0.43 (sube a 1.93 en la fase 5).
  - **Dominio**: además de lo previsto, `Timestamp` (segundos Unix) e `ImportFailure` (ruta + motivo). El formato se detecta por extensión al importar; por firma, en cada lector.
  - **SQLite**: `books.path` con `COLLATE NOCASE` (en Windows las rutas no distinguen mayúsculas); tablas `STRICT` y `CHECK` en `format`. Errores `CoreError::NonUnicodePath` y `CoreError::SchemaTooNew` (base de datos de una versión futura).
  - **Identificador** `com.nebulareader.reader` (acabar en `.app` choca con macOS). Datos: `%LOCALAPPDATA%\com.nebulareader.reader\library.db`; estado de ventana en `%APPDATA%\com.nebulareader.reader`.
  - **Importación**: `Library::add_scanned` separa el recorrido del disco (sin bloquear la biblioteca) de la inserción (una transacción). En las carpetas, los archivos no soportados se ignoran sin contarlos; solo cuentan los seleccionados explícitamente. No se siguen enlaces simbólicos.
  - **Ajustes**: el frontend solo puede leer y escribir claves de una lista blanca, con límite de tamaño.
  - **Memoria GPU**: las sombras difuminadas permanentes y los degradados radiales subían ~40–70 MB el *commit* del proceso GPU; se sustituyeron por degradados lineales y un borde (sombra solo al pasar el ratón). `backdrop-filter` se evita en elementos repetidos.
  - **Accesibilidad**: los glifos de icono llevan `aria-hidden` y las tarjetas un `aria-label` conciso.
  - **Pendiente o limitado**:
    - «Mostrar en carpeta» no está implementado;
    - el arrastrar y soltar no se ha podido verificar de forma automática;
    - si la biblioteca no se puede abrir al arrancar, en release el error solo se registra (no hay consola ni diálogo).
- Fase 2:
  - **`cover_status` en lugar de `cover_path`**: la miniatura vive siempre en `thumbs/<id>.jpg`, así que guardar la ruta solo podría quedar obsoleta. El estado (`pending`/`ready`/`failed`) evita reintentar archivos dañados; un fallo de E/S (p. ej. disco desconectado) no marca `failed`.
  - **Portadas bajo demanda**: las genera el protocolo la primera vez que la interfaz pide una portada visible (`loading="lazy"`), como mucho 2 en paralelo. JPEG de 320 px, calidad 82, con límites de decodificación de 16 384 px y 512 MB.
  - **Protocolo**: `/cover/{id}` y `/page/{id}/{index}` con `?v=<addedAt>`, que permite cachear de forma inmutable aunque SQLite reutilice un id. Solo se sirven libros de la biblioteca por id, nunca rutas.
  - **LRU de 3 documentos abiertos**, implementada a mano (sin el crate `lru`).
  - **Precarga**: 2 páginas por delante y 1 por detrás. Las páginas no se reescalan en Rust: la RAM en lectura se mantiene estable (ver métricas).
  - **Lector**: ajuste a la ventana, al ancho y 1:1; zoom (Ctrl+rueda, Ctrl ±, Ctrl 0); teclado; rueda con cambio de página en el borde; clic en los laterales; barra que se oculta sola; progreso guardado con 600 ms de retardo y al salir; el ajuste se recuerda (`readerFit`).
  - **Errores** con mensajes para el usuario; el detalle técnico queda en el registro.
  - **Accesibilidad**: la tarjeta es un contenedor con dos botones hermanos (abrir y «Más opciones»); un botón dentro de un `role="button"` quedaba oculto para lectores de pantalla.
  - **Pendiente o limitado**: portadas AVIF (no hay decodificador AVIF para evitar una dependencia nativa; las páginas AVIF sí se muestran porque las decodifica WebView2).
- Fase 3:
  - **Parser EPUB propio** sobre `zip` + `quick-xml` 0.42 (sin el crate `epub`): `container.xml` → OPF; metadatos (título, autores, idioma, serie de EPUB 3 y de Calibre); manifiesto y orden de lectura (`linear="no"` incluido); índice desde `nav` de EPUB 3 o, si no hay, NCX de EPUB 2; portada por `cover-image`, `<meta name="cover">` o una imagen con «cover» en el nombre. Las rutas se resuelven con decodificación `%XX` y se rechazan las que salen de la raíz (proptest). Tolerante con XML descuidado y con BOM.
  - **Metadatos al importar**: EPUB y `ComicInfo.xml`. Un archivo ilegible se importa con el título del nombre; los libros antiguos completan sus metadatos al generar la portada o al abrirlos. La búsqueda encuentra también por autor y serie.
  - **Seguridad del contenido EPUB** (validado con `<script>`, `onerror` y `onclick`: no se ejecuta nada):
    - el capítulo se descarga por `nebula://`, se sanea (fuera `script`, `iframe`, `object`, `embed`, `form`, `base`, `meta http-equiv`, atributos `on*` y URL `javascript:`) y se inserta en un `<iframe sandbox="allow-same-origin">` sin `allow-scripts`;
    - el protocolo sirve los recursos con `Content-Security-Policy: script-src 'none'` y `X-Content-Type-Options: nosniff`;
    - los enlaces externos se bloquean con un aviso;
    - la CSP de la app permite `connect-src`, `style-src` y `font-src` para `nebula`.
  - **Lector**: columnas CSS, dos por página desde 1000 px de ancho; enlaces internos con anclas; progreso global ponderado por el tamaño de cada documento; posición guardada como `Locator::Epub { spine, position }`, independiente del tamaño de letra y de ventana.
  - **Ajustes tipográficos** (`epubStyle`, persistido y validado): temas papel, sepia y oscuro; fuente del libro, serif o sans; tamaño 80–200 %; interlineado 1,2–2,0; márgenes estrecho, normal o amplio.
  - **Fallo corregido**: los `<style>` emiten `load` al cambiar su contenido y el listener de imágenes repaginaba en bucle (≈10 000 veces por segundo, renderizador por encima de 1 GB). El listener solo atiende imágenes y el estilo solo se reescribe si cambia.
  - **Pendiente o limitado**: las fuentes con tamaño fijo en `px` del CSS del libro no cambian con el ajuste; sin búsqueda de texto ni subrayados; EPUB con DRM o de diseño fijo no soportados.
- Fase 4:
  - **PDFium**: build `chromium/8179` de `bblanchon/pdfium-binaries` (BSD-3/Apache-2.0). La DLL no se versiona (`/src-tauri/resources/pdfium/` en `.gitignore`); va en el instalador como recurso. `pdfium-render` 0.9.6 (`pdfium_latest`, `thread_safe`, `image_latest`) tras la feature `pdf`; el `unsafe` queda en la dependencia.
  - **Sin documentos PDF abiertos en memoria**: cada render reabre el archivo (PDFium carga su índice de objetos de forma perezosa). RAM estable con 500 páginas.
  - **Render bajo demanda** en `/pdf/{id}/{página}?w={ancho}` al ancho en píxeles físicos (en escalones de 256 px, acotado a 64–4096 px). El zoom vuelve a renderizar. El «1:1» de PDF es A4 a 96 ppp.
  - **Portadas**: primera página a 320 px; se completan título y autor descartando títulos genéricos («Untitled», «Microsoft Word - …»).
  - **Sin `pdfium.dll`** la app arranca y los PDF muestran un mensaje para reinstalar; la falta del motor no marca las portadas como fallidas. Errores `CoreError::Protected` (contraseña) y `CoreError::PdfEngine`.
  - **Fallo corregido**: `rename_all` en un enum serde renombra variantes, no campos (`aspect_ratio` llegaba sin camelCase y se pedía `w=NaN`). Se usa `rename_all_fields`, con test.
  - **Pendiente o limitado**: PDF con contraseña: solo se avisa, no se pide.
- Fase 5:
  - **Backends**: `ArchiveBackend { Zip, Rar, SevenZ }`. **El formato se detecta por la firma**, no por la extensión (muchos `.cbr` son ZIP y viceversa). RAR con `unrar` 0.5.8 (UnRAR oficial en C++, compilada con `cc`); 7z con `sevenz-rust2` 0.25 (solo descompresión). **MSRV 1.93** por `sevenz-rust2`.
  - **Lectura secuencial**: RAR solo se lee en orden (en sólidos hay que descomprimir lo anterior). Al pedir una página se leen también las 3 siguientes y se guardan en una caché de 8 páginas por documento; igual con 7z sólidos.
  - **Cifrado**: RAR con datos o cabeceras cifradas y 7z con contraseña dan `CoreError::Protected`.
  - **Enlazado**: `unrar_sys` usa funciones del registro de Windows sin declarar `advapi32`; la enlaza un `build.rs` (un bloque `extern` exigiría `unsafe`).
  - **Fixtures de RAR** (`crates/nebula-core/tests/fixtures/*.cbr`): creados con WinRAR porque no hay forma libre de crear RAR. Sin fixture RAR4 (WinRAR ya no lo crea). Los 7z se generan en el test.
  - **Migración 4**: `books.reader_options` (JSON con `layout` y `direction`), comando `book_options_set` (JSON válido, máximo 2 KB).
  - **Lector** (`ComicReader`, también para PDF):
    - **doble página**: la portada y las páginas apaisadas van solas; los pliegos se recalculan al conocer las dimensiones, que se obtienen en la precarga;
    - **manga**: invierte pliegos, flechas, zonas de clic y barra de páginas;
    - **webtoon**: columna de hasta 900 px; solo se montan las páginas cercanas (±3) y el resto son huecos de altura estimada, compensando el desplazamiento cuando cambia la altura de una página por encima.
  - **Pendiente o limitado**: no se lee `Manga=YesAndRightToLeft` de `ComicInfo.xml`; no se piden contraseñas; RAR multivolumen no probado; en doble página no se pueden desplazar los pliegos una página.
- Fase 6:
  - **Migración 5**: `books.finished_at`, `books.missing`, tablas `bookmarks`, `collections` (nombre único sin distinguir mayúsculas) y `collection_books` (borrado en cascada). Los libros con progreso ≥ 99,9 % se marcan como terminados al migrar. Probada sobre una copia de la BD real de v0.5.0 y con un test que reconstruye el esquema v4.
  - **Estado de lectura** (`unread`/`reading`/`finished`) calculado del progreso y de `finished_at`. Marcar «no leído» borra el progreso. Terminados y desaparecidos no salen en «Continuar leyendo».
  - **Carpetas de la biblioteca y revisión** (en lugar de «carpetas vigiladas»): sin vigilancia en segundo plano, por el objetivo de bajo consumo. «Revisar ahora» (y, opcionalmente, al iniciar) marca los desaparecidos, desmarca los que reaparecen, reconoce los **movidos** por nombre y tamaño (conservan progreso, marcadores y colecciones) y añade los nuevos. El disco se recorre sin bloquear la biblioteca (`plan_rescan` / `apply_rescan`). «Localizar archivo…» indica la nueva ruta de uno no encontrado.
  - **Marcadores**: Ctrl+D; etiquetas automáticas («Página 12», «Capítulo 3 · página 4»).
  - **Ajustes**: cada clave se valida en Rust (`settings.rs`) con su conjunto de valores permitidos. Las opciones de lectura por defecto se aplican a libros sin opciones propias.
  - **Accesibilidad**: flechas, Inicio y Fin en la cuadrícula con una sola parada de tabulación; menús contextuales con teclado (Mayús+F10, submenús con → y ←, Esc devuelve el foco); `<dialog>` modal con foco atrapado; texto terciario con contraste AA; alto contraste de Windows (`forced-colors`). Fallos corregidos: `content-visibility` recortaba el contorno de foco, `outline: none` lo eliminaba en los desplegables y `offsetTop` medido respecto a la propia tarjeta hacía saltar el foco al final.
  - **Pendiente o limitado**:
    - la búsqueda usa `LIKE`, que solo ignora mayúsculas en ASCII (`cómic` no encuentra `CÓMIC`); valorar FTS5 o normalización de acentos;
    - sin selección múltiple para añadir varios libros a una colección;
    - los archivos movidos se reconocen por nombre y tamaño, no por hash.
- Fase 7:
  - **Instalador NSIS**: por usuario (sin administrador), español e inglés, licencia MIT, LZMA. Icono propio (`assets/icon.svg`) generado con `tauri icon`.
  - **Asociaciones**: CBZ, CBR, CB7 y EPUB con ProgID propios (Windows 11 pide confirmar la app la primera vez). **Los PDF solo se añaden a «Abrir con»** (`windows/installer-hooks.nsh`): la asociación estándar de Tauri cambiaba la clase de `.pdf` del usuario y podía convertir Nebula Reader en el lector predeterminado sin preguntar. Verificado al instalar y desinstalar.
  - **`single-instance`** (el primer plugin registrado) y apertura por argumento (`files.rs`): las rutas del arranque esperan a que la interfaz las pida (`startup_files`); con la app abierta, la nueva instancia las reenvía (`open-files`) y se cierra. `book_for_path` añade el archivo si no estaba.
  - **`THIRD_PARTY_LICENSES.md`**: lo genera `npm run licenses` (`cargo tree -e normal` y dependencias de ejecución de npm), más los textos de PDFium y UnRAR. Todas permisivas (6 MPL-2.0 de Tauri, ninguna GPL).
  - **`opt-level`**: con `3` las portadas son un 9 % más rápidas y el resto igual, pero el ejecutable crece un 39 % (6,6 → 9,2 MB). **Se mantiene `"s"`.**
  - **Cuadrícula virtualizada** a partir de 150 elementos (filas visibles ±3): con 2034 libros el renderizador baja de 119 a 32 MB. Accesible con `aria-posinset`/`aria-setsize`. Fallo corregido: al saltar al final la altura de fila alternaba y el renderizador se colgaba; ahora se mide solo al cambiar el ancho, las tarjetas tienen altura fija y se desactiva el anclaje de desplazamiento.
  - **LRU de documentos, precarga y resolución de render de PDF**: se mantienen; las mediciones no mostraron crecimiento de memoria.
- Fase 8:
  - **Codificador** (`RawPage::to_jpeg`): `jpeg-encoder` 0.7.1 con `simd` (AVX2, detectado en ejecución) sobre los bytes BGRA de PDFium, quitando el relleno de fila. **Calidad 85**: con 90 el crate no submuestrea el color y tarda ≈56 ms; con 85, ≈40 ms, un 20 % menos de bytes y el texto igual al compararlo ampliado. Las portadas siguen con `image`.
  - **Cola de PDFium** (`src-tauri/src/pdf_queue.rs`): un hilo `pdfium` elige siempre el trabajo más útil: renders por cercanía a la página actual (que la interfaz comunica con `pdf_focus`); a igual distancia, el más estrecho (vista previa antes que nítida) y luego el más reciente; el texto, al final. Los trabajos pedidos **antes** del último cambio de página y a más de 8 páginas se descartan (503 sin caché); la condición «antes» evita descartar la página nueva si su petición llega antes que el aviso. La política (`Scheduler`) está separada del hilo y tiene tests.
  - **Desviación**: las portadas llaman a PDFium fuera de la cola. Solo se generan al recorrer la biblioteca, y meterlas obligaría a reestructurar su semáforo.
  - **Interfaz**: la vista previa de 384 px se muestra debajo mientras llega la nítida, salvo que esta se haya descargado hace poco (32 URL más recientes); al arrastrar la barra solo se piden vistas previas y nada se precarga; una página fallida o descartada se reintenta al volver a ella.
  - **Medido en la app** (release, PDF de 757 páginas, página a 768 px): Fin en 34 ms (vista previa) y 74 ms (nítida); arrastre de la página 0 a la 304 con una vista previa cada 15–25 ms y la nítida en 32 ms al soltar.
  - **8.6**: WebView2 sirve sin pedirlas las páginas vistas hace poco; solo vuelve a pedir las de cientos de páginas atrás. Una LRU en Rust añadiría memoria para un caso raro.
  - **Selección de texto** (`PdfEngine::text`, `PdfTextLayer.svelte`): fragmentos por línea convertidos con la misma transformación que el render (rotación incluida) a fracciones de la página; `<span>` transparentes estirados con `scaleX` (una sola maquetación por página) y `<br>` entre líneas para que el texto copiado conserve los saltos. Límites: 8000 fragmentos y 200 000 caracteres por página. Solo en modos de página y con la prioridad más baja.
  - **Licencias**: `jpeg-encoder` es `(MIT OR Apache-2.0) AND IJG`; `THIRD_PARTY_LICENSES.md` incluye la licencia IJG.
  - **Pendiente o limitado**:
    - RAM no medida con `scripts/measure.ps1` (la prueba automática se interrumpió). No hay cachés nuevas: la memoria añadida es la cola y el texto de hasta 40 páginas;
    - comprobar a mano el inicio de la selección: en la primera prueba automática quedó dos líneas por debajo del punto pulsado;
    - sin búsqueda de texto en PDF ni EPUB;
    - la barra de los cómics (CBZ/CBR/CB7) sigue pidiendo cada página intermedia al arrastrar.
- Fase 9:
  - **Índice de PDF** (`OutlineEntry { title, page, level }`): árbol de marcadores aplanado en orden de documento. La página sale del `/Dest` o, si no hay, de la acción `GoTo` (muchos PDF usan solo la acción); `page` es `None` si no lleva a una página del documento y la interfaz lo muestra desactivado. Títulos con espacios colapsados y como mucho 300 caracteres; los marcadores sin título se omiten, pero no sus hijos. Límites: 5000 entradas, 8 niveles y 20 000 nodos visitados, para que un árbol cíclico termine (con test).
  - **Apertura de PDF** (`PdfEngine::summary`): páginas, metadatos e índice con una sola apertura del archivo, que es la parte cara. Medido con `bench_pdf`: 845 páginas con 213 entradas, de 13,1 a 9,6 ms; 757 páginas sin índice, de 19,7 a 8,0 ms.
  - **Páginas del EPUB**: no existen en el archivo, dependen del tamaño y del estilo. Por decisión del usuario se calculan de verdad, no se estiman:
    - un iframe oculto con el tamaño del visible carga cada documento con el mismo saneado y estilo, espera a hojas de estilo, fuentes e imágenes (como mucho 1,5 s), cuenta las pantallas y calcula la página del ancla de cada entrada del índice. Al terminar se vacía para no retener el último capítulo con sus imágenes;
    - avanza capítulo a capítulo cediendo el hilo, empieza 400 ms después de abrir y se repite al cambiar el tamaño del lector, la fuente, el tamaño de letra, el interlineado o los márgenes (no el tema). Una medición en curso se abandona si cambia algo. Se recuerdan las 4 últimas paginaciones por tamaño y estilo;
    - el capítulo visible usa su recuento en vivo, que refleja imágenes cargadas tarde. Mientras se calcula, el pie muestra «página X/Y del capítulo»;
    - los capítulos no se guardan aparte en memoria: el protocolo los sirve con caché inmutable y la medición ya los deja en la caché de WebView2.
  - **Saltos de capítulo**: un capítulo es una entrada de **primer nivel** del índice (el usuario descartó saltar también entre subsecciones); sin índice, cada documento del spine. La flecha izquierda va al inicio del capítulo actual o, si ya está en él, al anterior; antes del primer capítulo, al principio del libro. La derecha, sin más capítulos, va al final.
  - **Índice lateral** (`TocPanel.svelte`, común a EPUB y PDF): columna de 300 px que solo abre y cierra su botón; cada documento empieza con ella cerrada (el usuario descartó recordarla entre libros). Un clic navega y el doble clic despliega o agrupa (el usuario descartó que el clic desplegara). Al abrir solo está desplegada la rama de la sección actual, que se sigue al leer. Con el panel abierto la página del EPUB es más estrecha, por eso hay que repaginar el libro.
  - **Desplegable «Fuente»**: las opciones eran `#000` sobre la lista nativa oscura; ahora usan los colores del tema y el lector declara `color-scheme` según el tema.
  - **Pendiente o limitado**:
    - la etiqueta de los marcadores EPUB sigue guardando «página N» del capítulo;
    - si una imagen tarda más de 1,5 s, el recuento de su capítulo puede quedar corto hasta que se visita;
    - sin medir el tiempo de cálculo en un EPUB grande, la RAM del iframe de medición ni el efecto de las optimizaciones del EPUB.
- Fase 10:
  - **Término**: el usuario pidió un «modo historia cartón»; en los lectores de libros se llama desplazamiento continuo (*scroll mode*). En cómics equivale al webtoon, que ya existía.
  - **Disposición** (`epubStyle.layout`: `double`, `scroll`): se guarda con el resto del estilo; la validación en Rust ya aceptaba cualquier objeto y la interfaz convierte cualquier otro valor (como el `single` de la opción descartada) en `double`. La lectura por páginas es la de siempre: dos columnas desde 1000 px de ancho y una a ancho completo en ventanas estrechas. La tira del modo continuo se centra con un ancho máximo de 46 `rem`, que escala con el tamaño de letra.
  - **Modo continuo**: cada documento del spine es una `<section>` dentro del mismo `<body>` del iframe. Se cargan capítulos hasta tener 2 pantallas de texto por encima y por debajo, y se descargan los que quedan a más de 4 (más que la precarga, para no cargar y descargar en bucle). Como en la tira conviven carpetas distintas y no puede haber un `<base>` por capítulo, las rutas del capítulo se vuelven absolutas (también `srcset`, `xlink:href` y las `url()` de sus `<style>`); las hojas de estilo se añaden una sola vez. Las clases y estilos del `<body>` de cada capítulo pasan a su sección.
  - **Posición estable**: el anclaje nativo de Chromium está desactivado (`overflow-anchor: none`) y se compensa a mano. Al añadir o quitar capítulos por encima se mide el primer capítulo que se queda. Para los cambios de altura posteriores (imágenes, fuentes) hay un ancla (elemento visible en lo alto y desplazamiento con el que se tomó) y un `ResizeObserver` por capítulo; si el desplazamiento no cambió, el contenido se movió solo y se compensa. **Fallo encontrado en la prueba**: Chromium recoloca el texto en cuanto conoce el tamaño de una imagen, antes de su evento `load`, y la actualización de cada fotograma (que llega antes que el observador) tomaba el ancla ya desplazada: un salto del índice quedaba 2262 px por encima del capítulo. La actualización corrige primero y después toma el ancla.
  - **Números de página**: por decisión del usuario, el índice y el pie muestran las páginas paginadas con una columna (la medición en segundo plano no cambia). La sección actual se calcula con la posición real de los títulos (el primer cuarto de la vista), no con la página equivalente, que podía dar una subsección de la misma página.
  - **Medido en la app** (compilación de desarrollo con depuración, así que los totales son mayores que en release): el renderizador ocupa lo mismo en continuo que en una página (134 frente a 133 MiB) y la ventana de capítulos se queda en 1–6 documentos.
  - **Barra de páginas** (10.5): un `input range` como el del PDF. Con la paginación calculada va por páginas del libro; mientras se calcula, por fracción del libro según el tamaño de los documentos. Al arrastrar solo cambia la vista previa; se navega al soltar (o con cada pulsación de teclado), para no cargar los capítulos intermedios. La vista previa es la página real en miniatura: un iframe con el tamaño y estilo del lector, escalado a 240 px de ancho, que solo carga un documento al cambiar de capítulo (dentro del mismo, desplaza la página) y como mucho cada 80 ms; libera el capítulo 3 s después de ocultarse. Debajo, la página y la sección. **Fallo encontrado en la prueba**: en modo continuo, saltar al inicio de una página mostraba la anterior, porque el desplazamiento es un número entero de píxeles y la fracción quedaba un pelo por debajo; se calcula con una tolerancia del 1 % de página.
  - **Pendiente o limitado**: las hojas de estilo de los capítulos se acumulan en el documento continuo mientras se lee (no se quitan al descargar el capítulo); RAM no medida en release.
- Optimizaciones de v1.3.1:
  - **Archivos sólidos** (`archive/solid.rs`): cada lectura de un RAR o 7z sólido volvía a descomprimir desde el principio, así que cada página costaba más que la anterior. Ahora un hilo conserva el descompresor donde se quedó y solo volver atrás o cambiar de bloque obliga a empezar. Hace falta un hilo porque el descompresor RAR no se puede mover entre hilos y el de 7z solo se recorre desde dentro de una función. **Coste**: el descompresor ocupa memoria mientras el cómic está abierto (≈40 MB más en el CBR de prueba). Se libera al cerrar el cómic o tras 2 minutos sin pedir páginas.
  - **7z con un solo hilo**: con varios, el descompresor guardaba en memoria trozos enteros ya descomprimidos.
  - **RAR y 7z no sólidos**: se lee solo la página pedida, sin adelantar las siguientes. La primera página y las portadas llegan antes (191 → 47 ms en el CB7 de prueba); cada página siguiente cuesta algo más, pero la precarga de la interfaz lo oculta.
  - **PDF**: los trabajos seguidos de un mismo libro comparten el archivo abierto (texto de la última página de un PDF de 750: de 11,0 a 1,6 ms). PDFium retiene los datos de cada página leída (≈1,3 MB por página en un PDF escaneado, 156 MB tras 120), por eso se reabre cada 16 trabajos y se cierra tras 2 s sin trabajo. PDFium se carga al usar el primer PDF, no al arrancar.
  - **`opt-level = 3` solo en los crates de imagen** (`image`, `jpeg-encoder`, `zune-core`, `zune-jpeg`): un 40 % menos de tiempo en el JPEG de una página de PDF y un 25 % menos en las portadas. La opción global, descartada en su día, hacía crecer el ejecutable un 39 %; con todos estos cambios crece un 1,6 %. En `lzma-rust2`, `sevenz-rust2` y `unrar_sys` no se notó.
  - **Importación y reescaneo**: los metadatos se leen con 4 hilos y se conserva el orden. En archivos nuevos la mayor parte del tiempo es el análisis del antivirus al abrirlos.
  - **Paginación del EPUB entre sesiones** (`pagination.ts`): se guardan en `localStorage` las 20 últimas. La clave incluye el libro, su tamaño, el tamaño y estilo del lector, la escala de pantalla y la versión del navegador. No se guarda si algún recurso no llegó a tiempo. Si cambia algo que mueva el texto en modo paginado hay que subir `PAGINATION_VERSION`.
  - **Servir páginas** ya no consulta SQLite si el documento está abierto, así que no espera a que termine una importación.
