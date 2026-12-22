//! Lectura de PDF con PDFium.
//!
//! PDFium se carga dinámicamente (`pdfium.dll`): si no está, la app sigue
//! funcionando y solo los PDF quedan deshabilitados.
//!
//! Las operaciones de [`PdfEngine`] abren y cierran el archivo cada vez, así que
//! la memoria no crece con el número de PDF consultados. Para varias operaciones
//! seguidas sobre el mismo PDF está [`PdfFile`]: evita repetir la apertura y la
//! búsqueda de la página, que en un documento de 750 páginas cuestan hasta 10 ms
//! por operación, y volver a cargar las fuentes.
//!
//! El render se separa en dos pasos: [`PdfEngine::render_raw`] (PDFium, que
//! está serializado) y [`RawPage::to_jpeg`] (CPU pura, paralelizable). Así quien
//! llama puede codificar fuera del turno de PDFium.

use std::path::{Path, PathBuf};

use pdfium_render::prelude::{
    PdfBitmapFormat, PdfBookmark, PdfDocument, PdfDocumentMetadataTagType, PdfPage, PdfPageIndex,
    PdfPoints, PdfRenderConfig, Pdfium, PdfiumError, PdfiumInternalError,
};
use serde::Serialize;

use crate::cover::{COVER_MAX_HEIGHT, COVER_WIDTH};
use crate::error::{CoreError, CoreResult};
use crate::metadata::BookMetadata;

/// Ancho máximo de render, en píxeles (protege frente a peticiones abusivas).
pub const MAX_RENDER_WIDTH: u32 = 4096;
/// Ancho mínimo de render.
pub const MIN_RENDER_WIDTH: u32 = 64;
/// Calidad JPEG de las páginas renderizadas. Por debajo de 90, `jpeg-encoder`
/// submuestrea el color (4:2:0): comparado a 1536 px, el texto se ve igual que
/// con 90 y codificar cuesta ≈40 ms en vez de ≈56 ms, con un 20 % menos de bytes.
const JPEG_QUALITY: u8 = 85;
/// Máximo de fragmentos de texto devueltos por página (protege frente a PDF
/// hostiles o patológicos; una página densa real tiene unos cientos).
pub const MAX_TEXT_SPANS: usize = 8_000;
/// Máximo de caracteres de texto por página.
pub const MAX_TEXT_CHARS: usize = 200_000;
/// Ancho virtual usado para convertir coordenadas de texto: con este ancho el
/// redondeo a píxeles enteros de PDFium es despreciable.
const TEXT_GRID: i32 = 10_000;
/// Máximo de entradas del índice (marcadores) que se devuelven.
pub const MAX_OUTLINE_ENTRIES: usize = 5_000;
/// Profundidad máxima del índice que se conserva (como en EPUB).
const MAX_OUTLINE_DEPTH: u32 = 8;
/// Nodos del árbol de marcadores visitados como máximo. Un PDF dañado u
/// hostil puede tener enlaces `/Next` o `/First` cíclicos: este tope (junto
/// con el de profundidad) garantiza que el recorrido termina.
const MAX_OUTLINE_NODES: usize = 20_000;
/// Longitud máxima del título de un marcador, en caracteres.
const MAX_OUTLINE_TITLE_CHARS: usize = 300;

/// Motor PDF cargado. Es `Send + Sync` (feature `thread_safe` de
/// `pdfium-render`, que serializa las llamadas a PDFium).
pub struct PdfEngine {
    pdfium: Pdfium,
}

impl std::fmt::Debug for PdfEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PdfEngine").finish_non_exhaustive()
    }
}

/// Página renderizada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedPage {
    /// JPEG.
    pub jpeg: Vec<u8>,
    /// Ancho en píxeles.
    pub width: u32,
    /// Alto en píxeles.
    pub height: u32,
}

/// Página renderizada sin codificar: píxeles contiguos (sin relleno de fila).
#[derive(Clone, PartialEq, Eq)]
pub struct RawPage {
    pixels: Vec<u8>,
    width: u16,
    height: u16,
    layout: PixelLayout,
}

impl std::fmt::Debug for RawPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RawPage")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("layout", &self.layout)
            .finish_non_exhaustive()
    }
}

/// Orden de los canales en [`RawPage`], tal como lo entrega PDFium.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PixelLayout {
    Bgra,
    Bgr,
    Gray,
}

impl PixelLayout {
    fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Bgra => 4,
            Self::Bgr => 3,
            Self::Gray => 1,
        }
    }

    fn color_type(self) -> jpeg_encoder::ColorType {
        match self {
            Self::Bgra => jpeg_encoder::ColorType::Bgra,
            Self::Bgr => jpeg_encoder::ColorType::Bgr,
            Self::Gray => jpeg_encoder::ColorType::Luma,
        }
    }
}

impl RawPage {
    /// Ancho en píxeles.
    pub fn width(&self) -> u32 {
        u32::from(self.width)
    }

    /// Alto en píxeles.
    pub fn height(&self) -> u32 {
        u32::from(self.height)
    }

    /// Codifica la página como JPEG.
    ///
    /// Usa `jpeg-encoder` (SIMD) en lugar del codificador de `image`: medido
    /// con páginas de 1536 px, ≈40 ms frente a 70–120 ms.
    ///
    /// # Errors
    /// [`CoreError::Image`] si el codificador rechaza los datos.
    pub fn to_jpeg(&self) -> CoreResult<RenderedPage> {
        let mut jpeg = Vec::with_capacity(self.pixels.len() / 8);
        jpeg_encoder::Encoder::new(&mut jpeg, JPEG_QUALITY)
            .encode(
                &self.pixels,
                self.width,
                self.height,
                self.layout.color_type(),
            )
            .map_err(|e| CoreError::Image(e.to_string()))?;
        Ok(RenderedPage {
            jpeg,
            width: self.width(),
            height: self.height(),
        })
    }
}

/// Texto de una página con su posición, para superponerlo a la imagen y
/// poder seleccionarlo.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct PageText {
    /// Fragmentos en orden de lectura de PDFium.
    pub spans: Vec<TextSpan>,
}

/// Fragmento de texto de una línea. Las coordenadas son fracciones (0–1) del
/// ancho y alto de la página tal como se muestra (con su rotación), con el
/// origen arriba a la izquierda.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TextSpan {
    /// Texto.
    pub text: String,
    /// Borde izquierdo.
    pub x: f32,
    /// Borde superior.
    pub y: f32,
    /// Ancho.
    pub w: f32,
    /// Alto.
    pub h: f32,
}

/// Entrada del índice (marcadores o *outline*) de un PDF, en orden de
/// documento. El árbol se aplana: la jerarquía queda en `level`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutlineEntry {
    /// Texto mostrado.
    pub title: String,
    /// Página de destino (desde 0). `None` si el marcador no lleva a una
    /// página de este documento (sin destino, enlace web, otro archivo…).
    pub page: Option<u32>,
    /// Nivel de anidamiento (0 = raíz).
    pub level: u32,
}

/// Información de un PDF.
#[derive(Debug, Clone, PartialEq)]
pub struct PdfInfo {
    /// Número de páginas.
    pub page_count: u32,
    /// Proporción alto/ancho de la primera página (para maquetar antes de renderizar).
    pub aspect_ratio: f64,
}

/// Todo lo que el lector necesita al abrir un PDF (ver [`PdfEngine::summary`]).
#[derive(Debug, Clone, PartialEq)]
pub struct PdfSummary {
    /// Páginas y proporción.
    pub info: PdfInfo,
    /// Título y autor.
    pub metadata: BookMetadata,
    /// Índice (vacío si no tiene).
    pub outline: Vec<OutlineEntry>,
}

/// Datos para la biblioteca obtenidos al renderizar la primera página.
#[derive(Debug)]
pub struct PdfCover {
    /// Número de páginas del documento.
    pub page_count: u32,
    /// Título y autor.
    pub metadata: BookMetadata,
    /// Miniatura JPEG, limitada a las dimensiones de la caché de portadas.
    pub jpeg: Vec<u8>,
}

impl PdfEngine {
    /// Carga PDFium desde una biblioteca concreta (`…/pdfium.dll`).
    ///
    /// # Errors
    /// [`CoreError::PdfEngine`] si no existe o no es una versión compatible.
    pub fn load(library: &Path) -> CoreResult<Self> {
        let bindings =
            Pdfium::bind_to_library(library).map_err(|e| CoreError::PdfEngine(e.to_string()))?;
        Ok(Self {
            pdfium: Pdfium::new(bindings),
        })
    }

    fn open<'a>(&'a self, path: &Path) -> CoreResult<PdfDocument<'a>> {
        // Se comprueba antes para dar un error de E/S claro (p. ej. disco desconectado).
        std::fs::metadata(path).map_err(|e| CoreError::io(path, e))?;
        self.pdfium
            .load_pdf_from_file(path, None)
            .map_err(|e| pdf_error(path, e))
    }

    /// Número de páginas y proporción de la primera.
    ///
    /// # Errors
    /// Ver [`pdf_error`]: archivo inexistente, dañado o protegido.
    pub fn info(&self, path: &Path) -> CoreResult<PdfInfo> {
        document_info(&self.open(path)?, path)
    }

    /// Metadatos (título y autor) del PDF.
    ///
    /// # Errors
    /// Errores de apertura del archivo.
    pub fn metadata(&self, path: &Path) -> CoreResult<BookMetadata> {
        Ok(document_metadata(&self.open(path)?))
    }

    /// Índice del documento (marcadores), aplanado en orden de lectura.
    ///
    /// Un PDF sin marcadores devuelve una lista vacía. Se conservan como
    /// mucho [`MAX_OUTLINE_ENTRIES`] entradas y 8 niveles; los marcadores sin
    /// título se omiten (sus hijos se conservan).
    ///
    /// # Errors
    /// Errores de apertura del archivo.
    pub fn outline(&self, path: &Path) -> CoreResult<Vec<OutlineEntry>> {
        Ok(document_outline(&self.open(path)?, path))
    }

    /// [`info`](Self::info), [`metadata`](Self::metadata) y
    /// [`outline`](Self::outline) con una sola apertura del archivo, que es
    /// la parte cara (2–15 ms medidos con PDF reales de 750–850 páginas).
    ///
    /// # Errors
    /// Los de [`info`](Self::info).
    pub fn summary(&self, path: &Path) -> CoreResult<PdfSummary> {
        let document = self.open(path)?;
        Ok(PdfSummary {
            info: document_info(&document, path)?,
            metadata: document_metadata(&document),
            outline: document_outline(&document, path),
        })
    }

    /// Lee los metadatos y genera la portada con una sola apertura, sin recorrer el índice.
    ///
    /// # Errors
    /// Errores de apertura, de render o de codificación. [`CoreError::NoPages`]
    /// si el documento está vacío.
    pub fn cover(&self, path: &Path) -> CoreResult<PdfCover> {
        let document = self.open(path)?;
        let page_count = u32::try_from(document.pages().len()).unwrap_or_default();
        if page_count == 0 {
            return Err(CoreError::NoPages(path.to_path_buf()));
        }
        let metadata = document_metadata(&document);
        let first = page(&document, path, 0)?;
        let raw = Self::render_page(&first, path, COVER_WIDTH, COVER_MAX_HEIGHT)?;
        Ok(PdfCover {
            page_count,
            metadata,
            jpeg: raw.to_jpeg()?.jpeg,
        })
    }

    /// Renderiza una página a `width` píxeles de ancho (acotado) como JPEG.
    ///
    /// Equivale a [`render_raw`](Self::render_raw) seguido de [`RawPage::to_jpeg`].
    ///
    /// # Errors
    /// - [`CoreError::PageOutOfRange`] si la página no existe.
    /// - Errores de apertura, de render o de codificación.
    pub fn render(&self, path: &Path, index: u32, width: u32) -> CoreResult<RenderedPage> {
        self.render_raw(path, index, width)?.to_jpeg()
    }

    /// Renderiza una página a `width` píxeles de ancho (acotado) sin codificar.
    ///
    /// # Errors
    /// Errores de apertura y los de [`PdfFile::render_raw`].
    pub fn render_raw(&self, path: &Path, index: u32, width: u32) -> CoreResult<RawPage> {
        self.open_file(path)?.render_raw(index, width)
    }

    /// Texto de una página con la posición de cada fragmento.
    ///
    /// # Errors
    /// Errores de apertura y los de [`PdfFile::text`].
    pub fn text(&self, path: &Path, index: u32) -> CoreResult<PageText> {
        self.open_file(path)?.text(index)
    }

    /// Abre un PDF para hacer varias operaciones seguidas sobre él. El archivo
    /// queda abierto mientras viva el resultado.
    ///
    /// # Errors
    /// Errores de apertura: archivo inexistente, dañado o protegido.
    pub fn open_file(&self, path: &Path) -> CoreResult<PdfFile<'_>> {
        Ok(PdfFile {
            document: self.open(path)?,
            path: path.to_path_buf(),
        })
    }

    fn render_page(
        page: &PdfPage<'_>,
        path: &Path,
        width: u32,
        max_height: u32,
    ) -> CoreResult<RawPage> {
        let config = PdfRenderConfig::new()
            .set_target_width(i32::try_from(width).unwrap_or(i32::MAX))
            // Acota páginas extremadamente alargadas.
            .set_maximum_height(i32::try_from(max_height).unwrap_or(i32::MAX))
            .render_form_data(true);
        let bitmap = page
            .render_with_config(&config)
            .map_err(|e| pdf_error(path, e))?;
        let layout = match bitmap.format().map_err(|e| pdf_error(path, e))? {
            PdfBitmapFormat::BGRA | PdfBitmapFormat::BGRx => PixelLayout::Bgra,
            PdfBitmapFormat::BGR => PixelLayout::Bgr,
            PdfBitmapFormat::Gray => PixelLayout::Gray,
        };
        let too_large = || CoreError::Image("página demasiado grande".to_owned());
        let width = u16::try_from(bitmap.width()).map_err(|_| too_large())?;
        let height = u16::try_from(bitmap.height()).map_err(|_| too_large())?;
        let pixels = compact_rows(
            bitmap.as_raw_bytes(),
            usize::from(width) * layout.bytes_per_pixel(),
            usize::from(height),
        )
        .ok_or_else(|| CoreError::Image("búfer de PDFium inesperado".to_owned()))?;
        Ok(RawPage {
            pixels,
            width,
            height,
            layout,
        })
    }
}

/// PDF abierto (ver [`PdfEngine::open_file`]).
pub struct PdfFile<'a> {
    document: PdfDocument<'a>,
    path: PathBuf,
}

impl std::fmt::Debug for PdfFile<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PdfFile")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl PdfFile<'_> {
    /// Ruta del archivo.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Renderiza una página a `width` píxeles de ancho (acotado) sin codificar.
    ///
    /// # Errors
    /// - [`CoreError::PageOutOfRange`] si la página no existe.
    /// - Errores de render.
    pub fn render_raw(&self, index: u32, width: u32) -> CoreResult<RawPage> {
        let page = page(&self.document, &self.path, index)?;
        let width = width.clamp(MIN_RENDER_WIDTH, MAX_RENDER_WIDTH);
        PdfEngine::render_page(&page, &self.path, width, MAX_RENDER_WIDTH * 4)
    }

    /// Texto de una página con la posición de cada fragmento.
    ///
    /// Se limita a [`MAX_TEXT_SPANS`] fragmentos y [`MAX_TEXT_CHARS`]
    /// caracteres; lo que exceda se descarta. Una página escaneada sin capa de
    /// texto devuelve una lista vacía.
    ///
    /// # Errors
    /// - [`CoreError::PageOutOfRange`] si la página no existe.
    /// - Errores de PDFium.
    pub fn text(&self, index: u32) -> CoreResult<PageText> {
        let path = self.path.as_path();
        let page = page(&self.document, path, index)?;
        let text = page.text().map_err(|e| pdf_error(path, e))?;
        // Se usa la misma transformación que el render (rotación incluida),
        // sobre una rejilla virtual, y se normaliza a fracciones de la página.
        let config = PdfRenderConfig::new().set_target_width(TEXT_GRID);
        let grid_w = f64::from(TEXT_GRID);
        let grid_h =
            grid_w * f64::from(page.height().value) / f64::from(page.width().value.max(1.0));
        let to_grid = |x: PdfPoints, y: PdfPoints| page.points_to_pixels(x, y, &config).ok();

        let mut spans = Vec::new();
        let mut chars = 0;
        for segment in text.segments().iter() {
            let content = segment.text();
            if content.trim().is_empty() {
                continue;
            }
            chars += content.chars().count();
            if spans.len() >= MAX_TEXT_SPANS || chars > MAX_TEXT_CHARS {
                tracing::debug!(path = %path.display(), index, "texto de página truncado");
                break;
            }
            let bounds = segment.bounds();
            let (Some((x1, y1)), Some((x2, y2))) = (
                to_grid(bounds.left(), bounds.top()),
                to_grid(bounds.right(), bounds.bottom()),
            ) else {
                continue;
            };
            let Some(span) = normalized_span(content, (x1, y1), (x2, y2), grid_w, grid_h) else {
                continue;
            };
            spans.push(span);
        }
        Ok(PageText { spans })
    }
}

fn document_info(document: &PdfDocument<'_>, path: &Path) -> CoreResult<PdfInfo> {
    let pages = document.pages();
    let page_count = u32::try_from(pages.len()).unwrap_or_default();
    if page_count == 0 {
        return Err(CoreError::NoPages(path.to_path_buf()));
    }
    let aspect_ratio = pages
        .get(0)
        .map(|page| f64::from(page.height().value) / f64::from(page.width().value.max(1.0)))
        .unwrap_or(1.414);
    Ok(PdfInfo {
        page_count,
        aspect_ratio,
    })
}

fn document_metadata(document: &PdfDocument<'_>) -> BookMetadata {
    let tag = |kind| {
        document
            .metadata()
            .get(kind)
            .map(|t| crate::xml::collapse_whitespace(t.value()))
            .filter(|v| !v.is_empty() && !looks_generated(v))
    };
    BookMetadata {
        title: tag(PdfDocumentMetadataTagType::Title),
        author: tag(PdfDocumentMetadataTagType::Author),
        series: None,
        series_index: None,
    }
}

fn document_outline(document: &PdfDocument<'_>, path: &Path) -> Vec<OutlineEntry> {
    let mut walk = OutlineWalk {
        page_count: document.pages().len(),
        budget: MAX_OUTLINE_NODES,
        entries: Vec::new(),
    };
    walk.visit(document.bookmarks().root(), 0);
    if walk.budget == 0 || walk.entries.len() >= MAX_OUTLINE_ENTRIES {
        tracing::debug!(path = %path.display(), "índice del PDF truncado");
    }
    walk.entries
}

/// Recorrido en profundidad del árbol de marcadores con topes de nodos,
/// entradas y profundidad.
struct OutlineWalk {
    page_count: PdfPageIndex,
    /// Nodos que aún se pueden visitar.
    budget: usize,
    entries: Vec<OutlineEntry>,
}

impl OutlineWalk {
    /// Visita `first` y sus hermanos siguientes, con sus descendientes.
    /// La recursión está acotada por [`MAX_OUTLINE_DEPTH`].
    fn visit(&mut self, first: Option<PdfBookmark<'_>>, level: u32) {
        let mut node = first;
        while let Some(bookmark) = node {
            if self.budget == 0 || self.entries.len() >= MAX_OUTLINE_ENTRIES {
                return;
            }
            self.budget -= 1;
            if let Some(title) = bookmark.title().as_deref().and_then(clean_title) {
                self.entries.push(OutlineEntry {
                    title,
                    page: bookmark_page(&bookmark, self.page_count),
                    level,
                });
            }
            if level < MAX_OUTLINE_DEPTH {
                self.visit(bookmark.first_child(), level + 1);
            }
            node = bookmark.next_sibling();
        }
    }
}

/// Página de destino de un marcador: su `/Dest` o, si no tiene, el destino de
/// su acción `GoTo`. `None` si no existe o cae fuera del documento.
fn bookmark_page(bookmark: &PdfBookmark<'_>, page_count: PdfPageIndex) -> Option<u32> {
    let index = match bookmark.destination() {
        Some(destination) => destination.page_index().ok(),
        None => bookmark.action().and_then(|action| {
            action
                .as_local_destination_action()
                .and_then(|local| local.destination().ok())
                .and_then(|destination| destination.page_index().ok())
        }),
    }?;
    if (0..page_count).contains(&index) {
        u32::try_from(index).ok()
    } else {
        None
    }
}

/// Normaliza el título de un marcador: espacios colapsados y longitud
/// acotada. `None` si queda vacío.
fn clean_title(raw: &str) -> Option<String> {
    let title = crate::xml::collapse_whitespace(raw);
    if title.is_empty() {
        return None;
    }
    Some(match title.char_indices().nth(MAX_OUTLINE_TITLE_CHARS) {
        Some((cut, _)) => format!("{}…", &title[..cut]),
        None => title,
    })
}

/// Página `index` del documento, o [`CoreError::PageOutOfRange`].
fn page<'a>(document: &PdfDocument<'a>, path: &Path, index: u32) -> CoreResult<PdfPage<'a>> {
    let pages = document.pages();
    let count = usize::try_from(pages.len()).unwrap_or_default();
    let page_index = i32::try_from(index)
        .ok()
        .filter(|i| usize::try_from(*i).is_ok_and(|i| i < count))
        .ok_or(CoreError::PageOutOfRange {
            index: index as usize,
            count,
        })?;
    pages.get(page_index).map_err(|e| pdf_error(path, e))
}

/// Quita el relleno de fin de fila que PDFium puede añadir (stride mayor que
/// `row_bytes`). `None` si el búfer no cuadra con las dimensiones.
fn compact_rows(bytes: Vec<u8>, row_bytes: usize, rows: usize) -> Option<Vec<u8>> {
    if rows == 0 || row_bytes == 0 {
        return None;
    }
    let stride = bytes.len() / rows;
    if stride < row_bytes || !bytes.len().is_multiple_of(rows) {
        return None;
    }
    if stride == row_bytes {
        return Some(bytes);
    }
    let mut out = Vec::with_capacity(row_bytes * rows);
    for row in bytes.chunks_exact(stride) {
        out.extend_from_slice(&row[..row_bytes]);
    }
    Some(out)
}

/// Convierte dos esquinas opuestas en la rejilla virtual en un fragmento con
/// coordenadas relativas. Descarta rectángulos vacíos o fuera de la página.
fn normalized_span(
    text: String,
    (x1, y1): (i32, i32),
    (x2, y2): (i32, i32),
    grid_w: f64,
    grid_h: f64,
) -> Option<TextSpan> {
    // Con rotación las esquinas pueden llegar intercambiadas.
    let (left, right) = (x1.min(x2), x1.max(x2));
    let (top, bottom) = (y1.min(y2), y1.max(y2));
    let fraction = |value: i32, total: f64| (f64::from(value) / total).clamp(0.0, 1.0);
    let (x, w) = (
        fraction(left, grid_w),
        fraction(right, grid_w) - fraction(left, grid_w),
    );
    let (y, h) = (
        fraction(top, grid_h),
        fraction(bottom, grid_h) - fraction(top, grid_h),
    );
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    // f32 sobra para posiciones en pantalla y reduce el JSON.
    #[allow(clippy::cast_possible_truncation)]
    Some(TextSpan {
        text,
        x: x as f32,
        y: y as f32,
        w: w as f32,
        h: h as f32,
    })
}

/// Títulos que los programas ponen por defecto y no aportan nada.
fn looks_generated(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    lower == "untitled"
        || lower.starts_with("microsoft word - ")
        || lower.ends_with(".pdf")
        || lower.ends_with(".doc")
        || lower.ends_with(".docx")
}

fn pdf_error(path: &Path, error: PdfiumError) -> CoreError {
    match error {
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError) => {
            CoreError::Protected(path.to_path_buf())
        }
        other => CoreError::Archive {
            path: path.to_path_buf(),
            reason: other.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)] // Infraestructura de test.

    use super::*;

    #[test]
    fn generated_titles_are_ignored() {
        assert!(
            ["Untitled", "Microsoft Word - informe.docx", "scan001.pdf"]
                .iter()
                .all(|t| looks_generated(t))
        );
    }

    #[test]
    fn real_titles_are_kept() {
        assert!(!looks_generated("Manual de Rust"));
    }

    #[test]
    fn outline_titles_are_cleaned() {
        assert_eq!(
            clean_title("  Capítulo\n\t 2 ").as_deref(),
            Some("Capítulo 2")
        );
        assert_eq!(clean_title(" \n "), None);
    }

    #[test]
    fn long_outline_titles_are_cut_on_a_char_boundary() {
        let title = clean_title(&"á".repeat(MAX_OUTLINE_TITLE_CHARS + 10)).expect("título");
        assert_eq!(title.chars().count(), MAX_OUTLINE_TITLE_CHARS + 1);
        assert!(title.ends_with('…'));
    }

    #[test]
    fn compact_rows_keeps_tight_buffers() {
        let bytes = vec![1, 2, 3, 4, 5, 6];
        assert_eq!(compact_rows(bytes.clone(), 3, 2), Some(bytes));
    }

    #[test]
    fn compact_rows_removes_padding() {
        // Dos filas de 3 bytes con 1 byte de relleno cada una.
        let bytes = vec![1, 2, 3, 0, 4, 5, 6, 0];
        assert_eq!(compact_rows(bytes, 3, 2), Some(vec![1, 2, 3, 4, 5, 6]));
    }

    #[test]
    fn compact_rows_rejects_short_buffers() {
        assert_eq!(compact_rows(vec![1, 2, 3], 3, 2), None);
        assert_eq!(compact_rows(vec![1, 2, 3, 4, 5], 2, 2), None);
        assert_eq!(compact_rows(Vec::new(), 3, 0), None);
    }

    #[test]
    fn spans_are_normalized_with_swapped_corners() {
        let span = normalized_span("Hola".to_owned(), (500, 800), (100, 200), 1000.0, 1000.0)
            .expect("fragmento válido");
        assert_eq!((span.x, span.y, span.w, span.h), (0.1, 0.2, 0.4, 0.6),);
    }

    #[test]
    fn empty_or_outside_spans_are_dropped() {
        assert!(normalized_span("x".to_owned(), (10, 10), (10, 20), 100.0, 100.0).is_none());
        assert!(normalized_span("x".to_owned(), (200, 200), (300, 300), 100.0, 100.0).is_none());
    }

    #[test]
    fn jpeg_encoding_accepts_every_layout() {
        for (layout, bpp) in [
            (PixelLayout::Bgra, 4),
            (PixelLayout::Bgr, 3),
            (PixelLayout::Gray, 1),
        ] {
            let page = RawPage {
                pixels: vec![200; 16 * 8 * bpp],
                width: 16,
                height: 8,
                layout,
            };
            let jpeg = page.to_jpeg().expect("codificar");
            assert_eq!((jpeg.width, jpeg.height), (16, 8));
            assert!(jpeg.jpeg.starts_with(&[0xFF, 0xD8]));
        }
    }
}
